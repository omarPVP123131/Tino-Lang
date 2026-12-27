//! `tino-verify`: verificador independiente de certificados (RFC 0006).
//!
//! Modos:
//! - `tino-verify <cert> <source> [target]`: verifica y sale 0/1/2.
//! - `tino-verify` (sin argumentos): modo lanzador de una aplicacion
//!   instalada por `tino install`; se verifica a si misma (seccion 4
//!   del RFC) y lanza la carga util solo si el certificado es valido.

mod arith;
mod cert;
mod replay;

use std::io::Write;
use std::process::exit;

fn strerror(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "No such file or directory".to_string(),
        std::io::ErrorKind::PermissionDenied => "Permission denied".to_string(),
        _ => e.to_string(),
    }
}

/// ¿El ejecutable actual lleva el pie `TINOAPP1`? (RFC 0006, sec. 4:
/// el lanzador se detecta antes de mirar los argumentos.)
fn has_app_footer() -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let path = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return false,
    };
    let mut f = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let len = match f.metadata() {
        Ok(m) => m.len(),
        Err(_) => return false,
    };
    if len < FOOTER_LEN as u64 {
        return false;
    }
    if f.seek(SeekFrom::End(-(FOOTER_LEN as i64))).is_err() {
        return false;
    }
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic).is_ok()
        && (&magic == FOOTER_MAGIC || &magic == FOOTER_MAGIC2)
}

fn main() {
    // Modo lanzador: si el ejecutable lleva el pie, se entra aqui
    // antes de mirar argumentos (los argumentos son del payload).
    if has_app_footer() {
        match launch() {
            Ok(never) => match never {},
            Err(msg) => {
                eprintln!("error: {msg}");
                exit(1);
            }
        }
    }
    let args: Vec<String> = std::env::args().collect();
    let mut rest: Vec<String> = args[1..].to_vec();
    if !rest.is_empty() && rest[0] == "verify" {
        rest.remove(0);
    }
    if matches!(rest.first().map(|s| s.as_str()), Some("--help" | "-h" | "help")) {
        println!("usage: tino-verify <cert> <source> [target]");
        exit(0);
    }
    if rest.first().map(|s| s.starts_with('-')).unwrap_or(false) {
        eprintln!("usage: tino-verify <cert> <source> [target]");
        exit(2);
    }
    if rest.len() != 2 && rest.len() != 3 {
        eprintln!("usage: tino-verify <cert> <source> [target]");
        exit(2);
    }
    let mut blobs: Vec<Vec<u8>> = Vec::new();
    for p in &rest {
        match std::fs::read(p) {
            Ok(b) => blobs.push(b),
            Err(ex) => {
                eprintln!("error: cannot read {p}: {}", strerror(&ex));
                exit(1);
            }
        }
    }
    let cert_text = String::from_utf8_lossy(&blobs[0]).into_owned();
    let target = blobs.get(2).map(|b| b.as_slice());
    match cert::verify(&cert_text, &blobs[1], target, &rest[1], None) {
        Ok(()) => exit(0),
        Err(reason) => {
            eprintln!("error: certificate does not verify: {reason}");
            exit(1);
        }
    }
}

// ------------------------------------------------------------ modo lanzador

/// Pie de una aplicacion instalada (seccion 4 del RFC 0006):
/// 8 bytes de magia + 6 enteros uint64 LE (offset/largo de la carga,
/// el certificado y la fuente), para unos 56 bytes en total.
const FOOTER_MAGIC: &[u8; 8] = b"TINOAPP1";
/// Pie con seccion de fuentes de varios archivos (RFC 0008).
const FOOTER_MAGIC2: &[u8; 8] = b"TINOAPP2";
pub const FOOTER_LEN: usize = 56;

/// Seccion de fuentes con modulos (RFC 0008): conteo u32 y, por
/// archivo, largo u32 + ruta + largo u32 + texto (principal primero).
fn parse_section(bytes: &[u8]) -> Result<Vec<(String, String)>, String> {
    let mut pos: usize = 0;
    let mut take = |n: usize| -> Result<&[u8], String> {
        let end = pos
            .checked_add(n)
            .ok_or("corrupt application footer")?;
        let s = bytes.get(pos..end).ok_or("corrupt application footer")?;
        pos = end;
        Ok(s)
    };
    let count = {
        let b = take(4)?;
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for _ in 0..count {
        let dl = {
            let b = take(4)?;
            u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
        };
        let disp = String::from_utf8_lossy(take(dl)?).into_owned();
        let tl = {
            let b = take(4)?;
            u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
        };
        let text = String::from_utf8_lossy(take(tl)?).into_owned();
        out.push((disp, text));
    }
    Ok(out)
}

fn u64le(b: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[..8]);
    u64::from_le_bytes(a)
}

fn launch() -> Result<std::convert::Infallible, String> {
    let exe = std::fs::read("/proc/self/exe")
        .map_err(|_| "cannot read application file".to_string())?;
    if exe.len() < FOOTER_LEN
        || !matches!(
            &exe[exe.len() - FOOTER_LEN..exe.len() - FOOTER_LEN + 8],
            m if m == FOOTER_MAGIC || m == FOOTER_MAGIC2
        )
    {
        return Err("not a Tino application".to_string());
    }
    let foot = &exe[exe.len() - FOOTER_LEN..];
    let offs: Vec<u64> = (0..6).map(|i| u64le(&foot[8 + i * 8..])).collect();
    let limit = (exe.len() - FOOTER_LEN) as u64;
    let slice = |off: u64, len: u64| -> Result<&[u8], String> {
        let end = off.checked_add(len).ok_or("corrupt application footer")?;
        if end > limit {
            return Err("corrupt application footer".to_string());
        }
        Ok(&exe[off as usize..end as usize])
    };
    let payload = slice(offs[0], offs[1])?.to_vec();
    let cert_bytes = slice(offs[2], offs[3])?.to_vec();
    let section = slice(offs[4], offs[5])?.to_vec();
    let cert_text = String::from_utf8_lossy(&cert_bytes).into_owned();
    let magic2 = &exe[exe.len() - FOOTER_LEN..exe.len() - FOOTER_LEN + 8]
        == FOOTER_MAGIC2;
    let (source, source_name, embedded): (
        Vec<u8>,
        String,
        Option<Vec<(String, String)>>,
    ) = if magic2 {
        let files = parse_section(&section)?;
        let first = files.first().ok_or("corrupt application footer")?;
        let name = first.0.clone();
        let src = first.1.clone().into_bytes();
        (src, name, Some(files[1..].to_vec()))
    } else {
        (section, String::new(), None)
    };
    if let Err(reason) = cert::verify(
        &cert_text,
        &source,
        Some(&payload),
        &source_name,
        embedded.as_deref(),
    ) {
        return Err(format!("certificate does not verify: {reason}"));
    }
    exec_payload(&payload)
}

#[cfg(target_os = "linux")]
fn exec_payload(payload: &[u8]) -> Result<std::convert::Infallible, String> {
    use std::ffi::{CString, OsStr};
    use std::os::raw::{c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::FromRawFd;

    extern "C" {
        fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
        fn execveat(
            dirfd: c_int,
            pathname: *const c_char,
            argv: *const *const c_char,
            envp: *const *const c_char,
            flags: c_int,
        ) -> c_int;
        fn mkstemp(template: *mut c_char) -> c_int;
        fn unlink(pathname: *const c_char) -> c_int;
        fn fchmod(fd: c_int, mode: u32) -> c_int;
    }

    let argv_os: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let argv_c: Vec<CString> = argv_os
        .iter()
        .map(|a| {
            CString::new(a.as_bytes())
                .unwrap_or_else(|_| CString::new("tino-app").unwrap())
        })
        .collect();
    let env_c: Vec<CString> = std::env::vars_os()
        .map(|(k, val)| {
            let mut b: Vec<u8> = Vec::new();
            b.extend_from_slice(k.as_bytes());
            b.push(b'=');
            b.extend_from_slice(val.as_bytes());
            CString::new(b).unwrap_or_else(|_| CString::new("").unwrap())
        })
        .collect();
    let mut argv_ptrs: Vec<*const c_char> =
        argv_c.iter().map(|c| c.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut env_ptrs: Vec<*const c_char> =
        env_c.iter().map(|c| c.as_ptr()).collect();
    env_ptrs.push(std::ptr::null());
    let empty = CString::new("").unwrap();

    unsafe {
        // Camino principal: memfd_create + execveat(AT_EMPTY_PATH).
        let name = CString::new("tino-app").unwrap();
        let fd = memfd_create(name.as_ptr(), 1); // MFD_CLOEXEC
        if fd >= 0 {
            let mut f = std::fs::File::from_raw_fd(fd);
            let _ = f.write_all(payload);
            let _ = f.flush();
            execveat(
                fd,
                empty.as_ptr(),
                argv_ptrs.as_ptr(),
                env_ptrs.as_ptr(),
                0x1000, // AT_EMPTY_PATH
            );
            // Si execveat regreso, caemos al respaldo.
        }
        // Respaldo: archivo temporal anonimo.
        let mut tmpl: Vec<u8> = b"/tmp/tino-app-XXXXXX\0".to_vec();
        let tfd = mkstemp(tmpl.as_mut_ptr() as *mut c_char);
        if tfd >= 0 {
            unlink(tmpl.as_ptr() as *const c_char);
            let mut f = std::fs::File::from_raw_fd(tfd);
            let _ = f.write_all(payload);
            let _ = f.flush();
            fchmod(tfd, 0o700);
            execveat(
                tfd,
                empty.as_ptr(),
                argv_ptrs.as_ptr(),
                env_ptrs.as_ptr(),
                0x1000,
            );
        }
        let _ = OsStr::new(""); // silencio de uso en todas las rutas
    }
    Err(format!(
        "cannot launch payload: {}",
        std::io::Error::last_os_error()
    ))
}

#[cfg(not(target_os = "linux"))]
fn exec_payload(_payload: &[u8]) -> Result<std::convert::Infallible, String> {
    Err("launcher not supported on this platform".to_string())
}
