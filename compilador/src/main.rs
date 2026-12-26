//! Tino compiler — RFC 0002 fragment (values, types, expressions),
//! with compilation certificates and verified execution (RFC 0006).
//! Zero dependencies: only the Rust standard library. No linker, no libc:
//! the output is a static x86-64 Linux ELF written by hand.
//! Comments in Spanish, identifiers in English (P8).

use tino::{check, codegen, contract};

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

const USAGE: &str = "usage: tino <file.tino> [-o output]\n\
                     \x20      tino run <file.tino> [args...]\n\
                     \x20      tino verify <certificate> <source> [target]\n\
                     \x20      tino install <file.tino> -o <output>";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 2 {
        match args[1].as_str() {
            "run" => cmd_run(&args[2..]),
            "verify" => cmd_verify(&args[2..]),
            "install" => cmd_install(&args[2..]),
            _ => {}
        }
    }
    cmd_compile(&args);
}

/// Compila un .tino y emite su certificado (el camino historico).
fn cmd_compile(args: &[String]) {
    if args.len() < 2 {
        eprintln!("{USAGE}");
        exit(2);
    }
    let src_path = args[1].clone();
    let mut out_path: Option<String> = None;
    let mut i = 2;
    while i < args.len() {
        if args[i] == "-o" && i + 1 < args.len() {
            out_path = Some(args[i + 1].clone());
            i += 2;
        } else {
            eprintln!("{USAGE}");
            exit(2);
        }
    }
    let out_path = out_path.unwrap_or_else(|| {
        src_path.strip_suffix(".tino").unwrap_or(&src_path).to_string()
    });

    let (_bytes, image, cert_text) = compile_source(&src_path);
    let cert_path = format!("{out_path}.tinocert");
    if let Err(e) = std::fs::write(&cert_path, &cert_text) {
        eprintln!("error: cannot write {cert_path}: {e}");
        exit(2);
    }
    if let Err(e) = std::fs::write(&out_path, &image) {
        eprintln!("error: cannot write {out_path}: {e}");
        exit(2);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            &out_path,
            std::fs::Permissions::from_mode(0o755),
        );
    }
}

/// Lee, chequea, genera el ELF y construye el certificado.
/// Devuelve (bytes de la fuente, imagen ELF, texto del certificado).
/// Ante cualquier error estatico imprime y sale con 2 (como siempre).
fn compile_source(src_path: &str) -> (Vec<u8>, Vec<u8>, String) {
    let bytes = match std::fs::read(src_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot read {src_path}: {e}");
            exit(2);
        }
    };

    // UTF-8 invalid: mismo error que spec/tino_spec.py (seccion 2).
    let src = match String::from_utf8(bytes.clone()) {
        Ok(s) => s,
        Err(e) => {
            let start = e.utf8_error().valid_up_to();
            let line = bytes[..start].iter().filter(|&&c| c == b'\n').count() + 1;
            let nl = bytes[..start].iter().rposition(|&c| c == b'\n');
            let col = match nl {
                Some(k) => start - k,
                None => start + 1,
            };
            let lossy = String::from_utf8_lossy(&bytes);
            let disp: Vec<&str> = lossy.split('\n').collect();
            let err = check::StaticError {
                msg: "source is not valid UTF-8".to_string(),
                line,
                col,
                length: 1,
                note: Some(format!("invalid byte 0x{:02x}", bytes[start])),
                help: Some(
                    "Tino source must be UTF-8 encoded (RFC 0002, section 2)"
                        .to_string(),
                ),
            };
            eprintln!("{}", check::render(&err, src_path, &disp));
            exit(2);
        }
    };

    let lines: Vec<&str> = src.split('\n').collect();
    contract::cert_begin();
    let checked = check::run(&src);
    if !checked.statics.is_empty() {
        for e in &checked.statics {
            eprintln!("{}", check::render(e, src_path, &lines));
        }
        exit(2);
    }

    let image = match codegen::compile(&checked, src_path, &src) {
        Ok(im) => im,
        Err(e) => {
            eprintln!("{}", check::render(&e, src_path, &lines));
            exit(2);
        }
    };
    let cert_text = match contract::cert_build(&bytes, Some(&image)) {
        Ok(t) => t,
        Err((line, col)) => {
            let err = check::StaticError {
                msg: "certificate exceeds verifier bounds".to_string(),
                line: line as usize,
                col: col as usize,
                length: 1,
                note: None,
                help: Some(
                    "simplify the contracts so their proofs fit the verifier limits"
                        .to_string(),
                ),
            };
            eprintln!("{}", check::render(&err, src_path, &lines));
            exit(2);
        }
    };
    (bytes, image, cert_text)
}

// ------------------------------------------------------------ verificador

/// Localiza el binario `tino-verify`: junto al ejecutable `tino`
/// (lo que pide el RFC 0006 §4) o, en su defecto, en el PATH.
fn locate_verifier() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let cand = dir.join("tino-verify");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let cand = dir.join("tino-verify");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn require_verifier() -> PathBuf {
    match locate_verifier() {
        Some(p) => p,
        None => {
            eprintln!(
                "error: cannot find the 'tino-verify' verifier next to the compiler (or in PATH)"
            );
            exit(2);
        }
    }
}

/// Ejecuta `tino-verify verify <cert> <src> <target>` heredando
/// stdout/stderr. Devuelve el codigo de salida (1 si muere por senal).
fn verifier_status(verifier: &Path, cert: &str, src: &str, target: &str) -> Result<i32, String> {
    let st = Command::new(verifier)
        .arg("verify")
        .arg(cert)
        .arg(src)
        .arg(target)
        .status()
        .map_err(|e| format!("cannot run {}: {e}", verifier.display()))?;
    Ok(st.code().unwrap_or(1))
}

/// Par (ruta ELF, ruta certificado) en un directorio temporal unico.
fn temp_pair() -> (PathBuf, PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir()
        .join(format!("tino-{}-{nanos}", std::process::id()));
    let cert = {
        let mut s = base.clone().into_os_string();
        s.push(".tinocert");
        PathBuf::from(s)
    };
    (base, cert)
}

fn write_executable(path: &Path, bytes: &[u8]) {
    if let Err(e) = std::fs::write(path, bytes) {
        eprintln!("error: cannot write {}: {e}", path.display());
        exit(2);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            path,
            std::fs::Permissions::from_mode(0o755),
        );
    }
}

fn cleanup(pair: &(PathBuf, PathBuf)) {
    let _ = std::fs::remove_file(&pair.0);
    let _ = std::fs::remove_file(&pair.1);
}

/// Compila, verifica y, solo entonces, ejecuta el payload con exec
/// (RFC 0006 §4): el codigo de salida y las senales son los del payload.
fn cmd_run(rest: &[String]) -> ! {
    if rest.is_empty() {
        eprintln!("usage: tino run <file.tino> [args...]");
        exit(2);
    }
    let verifier = require_verifier();
    let src_path = rest[0].clone();
    let (_bytes, image, cert_text) = compile_source(&src_path);
    let pair = temp_pair();
    write_executable(&pair.0, &image);
    if let Err(e) = std::fs::write(&pair.1, &cert_text) {
        eprintln!("error: cannot write {}: {e}", pair.1.display());
        cleanup(&pair);
        exit(2);
    }
    match verifier_status(
        &verifier,
        &pair.1.to_string_lossy(),
        &src_path,
        &pair.0.to_string_lossy(),
    ) {
        Ok(0) => {}
        Ok(_) => {
            cleanup(&pair);
            exit(1);
        }
        Err(msg) => {
            eprintln!("error: {msg}");
            cleanup(&pair);
            exit(2);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(&pair.0).args(&rest[1..]).exec();
        eprintln!("error: cannot launch payload: {err}");
        cleanup(&pair);
        exit(1);
    }
    #[cfg(not(unix))]
    {
        let code = match Command::new(&pair.0).args(&rest[1..]).status() {
            Ok(st) => st.code().unwrap_or(1),
            Err(e) => {
                eprintln!("error: cannot launch payload: {e}");
                1
            }
        };
        cleanup(&pair);
        exit(code);
    }
}

/// Delega en `tino-verify verify ...` y sale con su codigo (0/1).
fn cmd_verify(rest: &[String]) -> ! {
    if rest.len() != 2 && rest.len() != 3 {
        eprintln!("usage: tino verify <certificate> <source> [target]");
        exit(2);
    }
    let verifier = require_verifier();
    let st = Command::new(&verifier).arg("verify").args(rest).status();
    match st {
        Ok(s) => exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("error: cannot run {}: {e}", verifier.display());
            exit(2);
        }
    }
}

/// Pie de 56 bytes de una aplicacion instalada (RFC 0006 §4).
fn app_footer(payload_off: u64, payload_len: u64, cert_off: u64,
              cert_len: u64, source_off: u64, source_len: u64) -> [u8; 56] {
    let mut f = [0u8; 56];
    f[..8].copy_from_slice(b"TINOAPP1");
    let vals = [payload_off, payload_len, cert_off, cert_len, source_off, source_len];
    for (i, v) in vals.iter().enumerate() {
        f[8 + i * 8..16 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    f
}

/// Compila, verifica y escribe un solo archivo autocontenido:
/// plantilla `tino-verify` + payload + certificado + fuente + pie.
fn cmd_install(rest: &[String]) -> ! {
    let mut src_path: Option<String> = None;
    let mut out_path: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "-o" && i + 1 < rest.len() {
            out_path = Some(rest[i + 1].clone());
            i += 2;
        } else if src_path.is_none() {
            src_path = Some(rest[i].clone());
            i += 1;
        } else {
            eprintln!("usage: tino install <file.tino> -o <output>");
            exit(2);
        }
    }
    let (src_path, out_path) = match (src_path, out_path) {
        (Some(s), Some(o)) => (s, o),
        _ => {
            eprintln!("usage: tino install <file.tino> -o <output>");
            exit(2);
        }
    };
    let verifier = require_verifier();
    let template = match std::fs::read(&verifier) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot read {}: {e}", verifier.display());
            exit(2);
        }
    };
    let (src_bytes, image, cert_text) = compile_source(&src_path);
    // Verificar antes de escribir nada (RFC 0006 §4).
    let pair = temp_pair();
    write_executable(&pair.0, &image);
    if let Err(e) = std::fs::write(&pair.1, &cert_text) {
        eprintln!("error: cannot write {}: {e}", pair.1.display());
        cleanup(&pair);
        exit(2);
    }
    match verifier_status(
        &verifier,
        &pair.1.to_string_lossy(),
        &src_path,
        &pair.0.to_string_lossy(),
    ) {
        Ok(0) => {}
        Ok(_) => {
            cleanup(&pair);
            exit(1);
        }
        Err(msg) => {
            eprintln!("error: {msg}");
            cleanup(&pair);
            exit(2);
        }
    }
    cleanup(&pair);

    let payload_off = template.len() as u64;
    let payload_len = image.len() as u64;
    let cert_off = payload_off + payload_len;
    let cert_len = cert_text.len() as u64;
    let source_off = cert_off + cert_len;
    let source_len = src_bytes.len() as u64;
    let mut app: Vec<u8> = Vec::with_capacity(
        template.len() + image.len() + cert_text.len() + src_bytes.len() + 56,
    );
    app.extend_from_slice(&template);
    app.extend_from_slice(&image);
    app.extend_from_slice(cert_text.as_bytes());
    app.extend_from_slice(&src_bytes);
    app.extend_from_slice(&app_footer(
        payload_off, payload_len, cert_off, cert_len, source_off, source_len,
    ));
    let out = Path::new(&out_path);
    let mut fh = match std::fs::File::create(out) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: cannot write {out_path}: {e}");
            exit(2);
        }
    };
    if let Err(e) = fh.write_all(&app) {
        eprintln!("error: cannot write {out_path}: {e}");
        exit(2);
    }
    drop(fh);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            out,
            std::fs::Permissions::from_mode(0o755),
        );
    }
    exit(0);
}
