//! Tino compiler — RFC 0002 fragment (values, types, expressions),
//! with compilation certificates and verified execution (RFC 0006).
//! Zero dependencies: only the Rust standard library. No linker, no libc:
//! the output is a static x86-64 Linux ELF written by hand.
//! Comments in Spanish, identifiers in English (P8).

use tino_syntax::parser::Item;
use tino_check::{check, contract};
use tino_codegen::codegen;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};

const USAGE: &str = "usage: tino <file.tino> [-o output]\n\
                     \x20      tino run <file.tino> [args...]\n\
                     \x20      tino verify <certificate> <source> [target]\n\
                     \x20      tino install <file.tino> -o <output>";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 2 && matches!(args[1].as_str(), "--help" | "-h" | "help") {
        println!("{USAGE}");
        return;
    }
    if args.len() >= 2 && args[1].starts_with('-') {
        eprintln!("{USAGE}");
        exit(2);
    }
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

    let (_bytes, _section, image, cert_text) =
        compile_source(&src_path);
    let cert_path = format!("{out_path}.tinocert");
    // Primero el ejecutable que el usuario nombro; si el certificado
    // no puede escribirse, no se deja un ejecutable huerfano.
    if let Err(e) = std::fs::write(&out_path, &image) {
        eprintln!("error: cannot write {out_path}: {e}");
        exit(2);
    }
    if let Err(e) = std::fs::write(&cert_path, &cert_text) {
        eprintln!("error: cannot write {cert_path}: {e}");
        let _ = std::fs::remove_file(&out_path);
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
/// Devuelve (bytes del principal, seccion de fuentes para instalar,
/// imagen ELF, texto del certificado).
/// Ante cualquier error estatico imprime y sale con 2 (como siempre).
fn compile_source(src_path: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>, String) {
    let bytes = match std::fs::read(src_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: cannot read {src_path}: {e}");
            exit(2);
        }
    };

    // UTF-8 invalid: mismo error que reference/tino_spec.py (seccion 2).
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
                file: None,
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
    // RFC 0008: expansion de modulos antes de chequear (DFS con
    // deduplicacion por ruta canonica; ciclos permitidos).
    let mut loader = Loader::new();
    if let Err((e, fi)) = loader.load(src_path, &src) {
        let f = &loader.files[fi];
        let flines: Vec<&str> = f.text.split('\n').collect();
        eprintln!("{}", check::render(&e, &f.display, &flines));
        exit(2);
    }
    let (items, file_of) = match loader.expand() {
        Ok(v) => v,
        Err((e, fi)) => {
            let f = &loader.files[fi];
            let flines: Vec<&str> = f.text.split('\n').collect();
            eprintln!("{}", check::render(&e, &f.display, &flines));
            exit(2);
        }
    };
    contract::cert_begin();
    if loader.files.len() > 1 {
        let hashes: Vec<String> = loader.files[1..]
            .iter()
            .map(|f| tino_syntax::sha256::sha256_hex(f.text.as_bytes()))
            .collect();
        contract::cert_set_modules(hashes);
    }
    let checked = check::run_files(items, file_of);
    if !checked.statics.is_empty() {
        for e in &checked.statics {
            let fi = e.file.unwrap_or(0);
            let f = &loader.files[fi];
            let flines: Vec<&str> = f.text.split('\n').collect();
            eprintln!("{}", check::render(e, &f.display, &flines));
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
                file: None,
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
    // Seccion de fuentes de la aplicacion instalada: sin modulos es
    // la fuente tal cual (pie TINOAPP1); con modulos, conteo + cada
    // fuente con su largo (pie TINOAPP2, RFC 0008 seccion 3).
    let section: Vec<u8> = if loader.files.len() > 1 {
        let mut v: Vec<u8> = Vec::new();
        v.extend(&(loader.files.len() as u32).to_le_bytes());
        for f in &loader.files {
            v.extend(&(f.display.len() as u32).to_le_bytes());
            v.extend(f.display.as_bytes());
            v.extend(&(f.text.len() as u32).to_le_bytes());
            v.extend(f.text.as_bytes());
        }
        v
    } else {
        bytes.clone()
    };
    (bytes, section, image, cert_text)
}

/// Error estatico de un modulo que no es solo declaraciones.
fn only_decl_error(line: usize, col: usize) -> check::StaticError {
    check::StaticError {
        msg: "only declarations may be imported".to_string(),
        line,
        col,
        length: 1,
        note: None,
        help: Some(
            "a module file holds only declarations; move the statements into a function"
                .to_string(),
        ),
        file: None,
    }
}

/// Error estatico de una declaracion 'extern' (RFC 0009, ffi-spec:
/// hasta el ABI ninguna es valida; espejo de _ffi_not_yet).
fn extern_error(line: usize, col: usize) -> check::StaticError {
    check::StaticError {
        msg: "'extern' declarations are not implemented yet".to_string(),
        line,
        col,
        length: 6,
        note: None,
        help: Some(
            "remove the 'extern' declaration until the FFI lands (RFC 0009)"
                .to_string(),
        ),
        file: None,
    }
}

/// Un archivo cargado por el cargador de modulos (RFC 0008).
struct LoadedFile {
    display: String,
    text: String,
    items: Vec<Item>,
}

/// Carga el principal y sus modulos en DFS (primera aparicion),
/// deduplicando por ruta canonica. Espejo del cargador del interprete.
struct Loader {
    files: Vec<LoadedFile>,
    index: HashMap<PathBuf, usize>,
}

impl Loader {
    fn new() -> Loader {
        Loader {
            files: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn load(
        &mut self,
        main_path: &str,
        main_text: &str,
    ) -> Result<(), (check::StaticError, usize)> {
        let key = std::fs::canonicalize(main_path)
            .unwrap_or_else(|_| PathBuf::from(main_path));
        self.visit(
            main_path.to_string(),
            main_text.to_string(),
            key,
        )?;
        Ok(())
    }

    fn visit(
        &mut self,
        display: String,
        text: String,
        key: PathBuf,
    ) -> Result<usize, (check::StaticError, usize)> {
        let idx = self.files.len();
        self.files.push(LoadedFile {
            display: display.clone(),
            text: text.clone(),
            items: Vec::new(),
        });
        self.index.insert(key, idx);
        let items =
            tino_syntax::parser::parse(&text).map_err(|e| (e, idx))?;
        self.files[idx].items = items;
        let uses: Vec<(String, usize, usize)> = self.files[idx]
            .items
            .iter()
            .filter_map(|it| match it {
                Item::Use { path, line, col } => {
                    Some((path.clone(), *line, *col))
                }
                _ => None,
            })
            .collect();
        for (rel, uline, ucol) in uses {
            let dir = Path::new(&display)
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default();
            let cand = dir.join(&rel);
            let key2 = std::fs::canonicalize(&cand)
                .unwrap_or_else(|_| cand.clone());
            if self.index.contains_key(&key2) {
                continue;
            }
            let bytes = std::fs::read(&cand).map_err(|_| {
                (
                    check::StaticError {
                        msg: format!("cannot read module '{rel}'"),
                        line: uline,
                        col: ucol,
                        length: rel.len() + 6,
                        note: None,
                        help: Some(
                            "check the path relative to this file"
                                .to_string(),
                        ),
                        file: Some(idx),
                    },
                    idx,
                )
            })?;
            let text2 = match String::from_utf8(bytes) {
                Ok(t) => t,
                Err(e) => {
                    let valid = e.utf8_error().valid_up_to();
                    let all = e.as_bytes();
                    let line = all[..valid]
                        .iter()
                        .filter(|&&c| c == b'\n')
                        .count()
                        + 1;
                    let col = match all[..valid].iter().rposition(|&c| c == b'\n')
                    {
                        Some(k) => valid - k,
                        None => valid + 1,
                    };
                    return Err((
                        check::StaticError {
                            msg: "source is not valid UTF-8".to_string(),
                            line,
                            col,
                            length: 1,
                            note: Some(format!(
                                "invalid byte 0x{:02x}",
                                all[valid]
                            )),
                            help: Some(
                                "Tino source must be UTF-8 encoded (RFC 0002, section 2)"
                                    .to_string(),
                            ),
                            file: Some(idx),
                        },
                        idx,
                    ));
                }
            };
            let disp2 = cand.to_string_lossy().into_owned();
            self.visit(disp2, text2, key2)?;
        }
        Ok(idx)
    }

    /// Items expandidos (sin los `use`) con el indice de archivo de
    /// cada uno. Los modulos solo aportan declaraciones (RFC 0008).
    fn expand(
        &self,
    ) -> Result<(Vec<Item>, Vec<usize>), (check::StaticError, usize)> {
        let mut items: Vec<Item> = Vec::new();
        let mut file_of: Vec<usize> = Vec::new();
        for (idx, f) in self.files.iter().enumerate() {
            for it in &f.items {
                match it {
                    Item::Use { .. } => continue,
                    Item::ExternDecl { line, col, .. } => {
                        return Err((extern_error(*line, *col), idx));
                    }
                    Item::Decl { .. } => {
                        items.push(it.clone());
                        file_of.push(idx);
                    }
                    Item::Fundef { name, line, col, .. } => {
                        if idx > 0 && name == "main" {
                            return Err((
                                only_decl_error(*line, *col),
                                idx,
                            ));
                        }
                        items.push(it.clone());
                        file_of.push(idx);
                    }
                    Item::Expr(e) => {
                        if idx > 0 {
                            return Err((
                                only_decl_error(e.line, e.col),
                                idx,
                            ));
                        }
                        items.push(it.clone());
                        file_of.push(idx);
                    }
                }
            }
        }
        Ok((items, file_of))
    }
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
    if matches!(rest.first().map(|s| s.as_str()), Some("--help" | "-h" | "help")) {
        println!("{USAGE}");
        exit(0);
    }
    if rest.is_empty() {
        eprintln!("usage: tino run <file.tino> [args...]");
        exit(2);
    }
    let verifier = require_verifier();
    let src_path = rest[0].clone();
    let (_bytes, _section, image, cert_text) =
        compile_source(&src_path);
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
    if matches!(rest.first().map(|s| s.as_str()), Some("--help" | "-h" | "help")) {
        println!("{USAGE}");
        exit(0);
    }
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

/// Pie de 56 bytes de una aplicacion instalada (RFC 0006 §4; la
/// magia TINOAPP2 marca la seccion de fuentes con modulos, RFC 0008).
fn app_footer(magic: &[u8; 8], payload_off: u64, payload_len: u64,
              cert_off: u64, cert_len: u64, source_off: u64,
              source_len: u64) -> [u8; 56] {
    let mut f = [0u8; 56];
    f[..8].copy_from_slice(magic);
    let vals = [payload_off, payload_len, cert_off, cert_len, source_off, source_len];
    for (i, v) in vals.iter().enumerate() {
        f[8 + i * 8..16 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    f
}

/// Compila, verifica y escribe un solo archivo autocontenido:
/// plantilla `tino-verify` + payload + certificado + fuente + pie.
fn cmd_install(rest: &[String]) -> ! {
    if matches!(rest.first().map(|s| s.as_str()), Some("--help" | "-h" | "help")) {
        println!("{USAGE}");
        exit(0);
    }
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
    let (_main_bytes, section, image, cert_text) =
        compile_source(&src_path);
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
    let source_len = section.len() as u64;
    let magic: &[u8; 8] = if cert_text.starts_with("TINO-CERT-2") {
        b"TINOAPP2"
    } else {
        b"TINOAPP1"
    };
    let mut app: Vec<u8> = Vec::with_capacity(
        template.len() + image.len() + cert_text.len() + section.len() + 56,
    );
    app.extend_from_slice(&template);
    app.extend_from_slice(&image);
    app.extend_from_slice(cert_text.as_bytes());
    app.extend_from_slice(&section);
    app.extend_from_slice(&app_footer(
        magic, payload_off, payload_len, cert_off, cert_len, source_off,
        source_len,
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
