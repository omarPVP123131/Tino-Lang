#!/usr/bin/env python3
"""Oraculo: el compilador debe hacer exactamente lo que dice spec/tino_spec.py.

Por cada programa de pruebas/oraculo/*.tino:
  - si el oraculo falla estatico (2): el compilador debe fallar igual,
    con el mismo stderr y sin stdout;
  - si el oraculo corre (0 o 1): el compilador debe compilarlo y el
    binario producido debe dar el mismo stdout, stderr y codigo.
Identificadores en ingles, comentarios en espanol (P8).
"""
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(HERE)
SPEC = os.path.join(REPO, "spec", "tino_spec.py")
CORPUS = os.path.join(HERE, "oraculo")
BIN = os.path.join(REPO, "compilador", "target", "debug", "tino")

def _find_verifier():
    for prof in ("release", "debug"):
        cand = os.path.join(REPO, "verificador", "target", prof,
                            "tino-verify")
        if os.path.exists(cand):
            return cand
    return None


VERIFY_BIN = _find_verifier()


def run(cmd, cwd=None):
    p = subprocess.run(cmd, capture_output=True, timeout=60, cwd=cwd)
    return (
        p.stdout.decode("utf-8", "replace"),
        p.stderr.decode("utf-8", "replace"),
        p.returncode,
    )


def main():
    if not os.path.exists(BIN):
        r = subprocess.run(
            ["cargo", "build"],
            cwd=os.path.join(REPO, "compilador"),
            capture_output=True,
            timeout=600,
        )
        if r.returncode != 0:
            print(r.stderr.decode()[-3000:])
            return 1
    programs = sorted(
        f for f in os.listdir(CORPUS) if f.endswith(".tino")
    )
    fails = []
    for name in programs:
        path = os.path.join(CORPUS, name)
        # el oraculo: mismas rutas relativas para identicos mensajes
        rel = os.path.join("pruebas", "oraculo", name)
        s_out, s_err, s_code = run([sys.executable, SPEC, rel], cwd=REPO)
        with tempfile.TemporaryDirectory() as tmp:
            exe = os.path.join(tmp, "prog")
            c_out, c_err, c_code = run([BIN, rel, "-o", exe], cwd=REPO)
            if s_code == 2:
                ok = (c_code == 2 and c_out == "" and c_err == s_err)
                detail = (f"compilador exit={c_code}\n-- stderr compilador --\n"
                          f"{c_err}-- stderr oraculo --\n{s_err}")
            else:
                if c_code != 0:
                    ok = False
                    detail = (f"no compilo (exit {c_code}):\n{c_err}")
                elif not os.path.exists(exe):
                    ok = False
                    detail = "no produjo binario"
                else:
                    r_out, r_err, r_code = run([exe])
                    ok = (r_out == s_out and r_err == s_err and r_code == s_code)
                    detail = (f"binario exit={r_code} (oraculo {s_code})\n"
                              f"-- stdout binario --\n{r_out}"
                              f"-- stdout oraculo --\n{s_out}"
                              f"-- stderr binario --\n{r_err}"
                              f"-- stderr oraculo --\n{s_err}")
                    # RFC 0006: nucleo del certificado identico entre
                    # espec y compilador, y tino-verify lo acepta.
                    cert_rust = exe + ".tinocert"
                    cert_spec = os.path.join(tmp, "spec.cert")
                    run([sys.executable, SPEC, rel, "--emit-cert",
                         cert_spec], cwd=REPO)

                    def nucleo(ruta):
                        with open(ruta) as fh:
                            return [ln for ln in fh.read().splitlines()
                                    if not ln.startswith("target-sha256 ")]

                    if not os.path.exists(cert_rust) \
                            or not os.path.exists(cert_spec):
                        ok = False
                        detail += "\nfalta certificado (compilador o espec)"
                    elif nucleo(cert_rust) != nucleo(cert_spec):
                        ok = False
                        detail += "\nnucleo del certificado difiere del espec"
                    elif VERIFY_BIN is not None:
                        for vargs in ([cert_rust, path, exe],
                                      [cert_spec, path]):
                            _vo, v_err, v_code = run(
                                [VERIFY_BIN] + vargs, cwd=REPO)
                            if v_code != 0:
                                ok = False
                                detail += (f"\ntino-verify exit={v_code}: "
                                           f"{v_err}")
                                break
            if ok:
                print(f"  {name}: OK")
            else:
                print(f"  {name}: FALLO\n{detail}")
                fails.append(name)
    if VERIFY_BIN is None:
        print("  (tino-verify no encontrado: se omite su aceptación; "
              "construyelo con cargo build --release en verificador/)")
    print(f"\nprogramas: {len(programs)} | correctos: "
          f"{len(programs) - len(fails)} | fallos: {len(fails)}")
    if fails:
        print("fallos:", ", ".join(fails))
        return 1
    print("compilador == oraculo en todo el corpus")
    return 0


if __name__ == "__main__":
    sys.exit(main())
