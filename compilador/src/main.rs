//! Tino compiler — RFC 0002 fragment (values, types, expressions).
//! Zero dependencies: only the Rust standard library. No linker, no libc:
//! the output is a static x86-64 Linux ELF written by hand.
//! Comments in Spanish, identifiers in English (P8).

mod check;
mod codegen;
mod contract;
mod lexer;
mod parser;
mod sha256;
mod types;

use std::process::exit;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: tino <file.tino> [-o output]");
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
            eprintln!("usage: tino <file.tino> [-o output]");
            exit(2);
        }
    }
    let out_path = out_path.unwrap_or_else(|| {
        src_path.strip_suffix(".tino").unwrap_or(&src_path).to_string()
    });

    let bytes = match std::fs::read(&src_path) {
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
            eprintln!("{}", check::render(&err, &src_path, &disp));
            exit(2);
        }
    };

    let lines: Vec<&str> = src.split('\n').collect();
    contract::cert_begin();
    let checked = check::run(&src);
    if !checked.statics.is_empty() {
        for e in &checked.statics {
            eprintln!("{}", check::render(e, &src_path, &lines));
        }
        exit(2);
    }

    let image =
        match codegen::compile(&checked, &src_path, &src) {
        Ok(im) => im,
        Err(e) => {
            eprintln!("{}", check::render(&e, &src_path, &lines));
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
            eprintln!("{}", check::render(&err, &src_path, &lines));
            exit(2);
        }
    };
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
