#!/usr/bin/env python3
"""Ayudante de scripts/ui-smoke.sh (solo biblioteca estándar, corre igual en Linux, macOS y Windows).

  ui-shot.py transcript <salida.jsonl> <cwd>
      Escribe un transcript sintético de Claude Code (prompts, herramientas, un error, uso de tokens)
      con horas recientes, para la grabadora de vuelo, el lector y las métricas.

  ui-shot.py check <captura.bmp> [--png <salida.png>] [--baseline <otra.bmp>] [--min-diff <fracción>]
      Valida la captura que deja NICTALOPE_SCREENSHOT (BMP de 32 bits): que exista, que tenga un tamaño
      razonable y que no sea de un solo color (cuenta colores distintos y la fracción del color
      dominante). Con --baseline exige además que difiera de esa otra captura en al menos --min-diff
      de los píxeles (el escenario cambió la pantalla). Con --png la convierte a PNG (sin Pillow).
      Imprime una línea `ok …` o `FALLA …` y sale con 0 o 1.
"""

import collections
import json
import struct
import sys
import time
import zlib


def read_bmp(path):
    """Devuelve (ancho, alto, píxeles BGRA de arriba hacia abajo)."""
    with open(path, "rb") as f:
        data = f.read()
    if len(data) < 54 or data[:2] != b"BM":
        raise ValueError("no es un BMP")
    offset = struct.unpack_from("<I", data, 10)[0]
    w, h = struct.unpack_from("<ii", data, 18)
    bpp = struct.unpack_from("<H", data, 28)[0]
    if bpp != 32:
        raise ValueError(f"BMP de {bpp} bits (se esperaban 32)")
    top_down = h < 0
    h = abs(h)
    row = w * 4
    pixels = data[offset : offset + row * h]
    if len(pixels) < row * h:
        raise ValueError("BMP truncado")
    if not top_down:
        pixels = b"".join(pixels[y * row : (y + 1) * row] for y in reversed(range(h)))
    return w, h, pixels


def write_png(path, w, h, bgra):
    """PNG RGB de 8 bits (se descarta el alfa: la captura es de una ventana opaca)."""
    n = w * h
    rgb = bytearray(n * 3)
    rgb[0::3] = bgra[2::4]
    rgb[1::3] = bgra[1::4]
    rgb[2::3] = bgra[0::4]
    row = w * 3
    raw = b"".join(b"\x00" + bytes(rgb[y * row : (y + 1) * row]) for y in range(h))

    def chunk(kind, body):
        c = kind + body
        return struct.pack(">I", len(body)) + c + struct.pack(">I", zlib.crc32(c) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 6))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)


def rgb_words(bgra):
    """Cada píxel como entero de 24 bits (sin alfa)."""
    words = memoryview(bgra).cast("I")
    return [v & 0xFFFFFF for v in words]


def check(args):
    path = args[0]
    opts = dict(zip(args[1::2], args[2::2]))
    try:
        w, h, px = read_bmp(path)
    except (OSError, ValueError) as e:
        print(f"FALLA {path}: {e}")
        return 1
    if w < 200 or h < 150:
        print(f"FALLA {path}: tamaño {w}x{h} demasiado chico")
        return 1
    colors = rgb_words(px)
    # Muestra uniforme de ~250 mil píxeles: sobra para contar colores y es rápido en Python.
    step = max(1, len(colors) // 250_000)
    sample = colors[::step]
    counts = collections.Counter(sample)
    distinct = len(counts)
    dominant = counts.most_common(1)[0][1] / len(sample)
    msg = f"{w}x{h}, {distinct} colores, dominante {dominant:.1%}"
    bad = None
    if distinct < 16:
        bad = "casi de un solo color (¿ventana negra o sin dibujar?)"
    elif dominant > 0.995:
        bad = "un color ocupa toda la captura"
    if bad is None and "--baseline" in opts:
        try:
            bw, bh, bpx = read_bmp(opts["--baseline"])
            if (bw, bh) == (w, h):
                base = rgb_words(bpx)
                diff = sum(1 for a, b in zip(sample, base[::step]) if a != b) / len(sample)
                msg += f", difiere {diff:.1%} del arranque"
                if diff < float(opts.get("--min-diff", "0.01")):
                    bad = "igual a la captura del arranque (¿no se abrió la vista?)"
            else:
                msg += f", tamaño distinto al arranque ({bw}x{bh})"
        except (OSError, ValueError) as e:
            msg += f", sin comparación ({e})"
    if "--png" in opts:
        write_png(opts["--png"], w, h, px)
    if bad:
        print(f"FALLA {path}: {bad} ({msg})")
        return 1
    print(f"ok {msg}")
    return 0


def transcript(args):
    out, cwd = args[0], args[1]
    now = time.time()

    def ts(minutes_ago):
        t = now - minutes_ago * 60
        return time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(t)) + ".000Z"

    model = "claude-opus-4-5"
    usage = lambda i, o, r=0: {"input_tokens": i, "output_tokens": o, "cache_read_input_tokens": r}  # noqa: E731
    base = {"cwd": cwd, "gitBranch": "demo"}
    lines = []
    n = 0

    def add(kind, minutes_ago, **rest):
        nonlocal n
        n += 1
        lines.append({"type": kind, "timestamp": ts(minutes_ago), **base, **rest})

    def asst(minutes_ago, content, u, stop=None):
        msg = {"id": f"m{n}", "model": model, "role": "assistant", "content": content, "usage": u}
        if stop:
            msg["stop_reason"] = stop
        add("assistant", minutes_ago, requestId=f"r{n}", message=msg)

    def tool(minutes_ago, tid, name, inp):
        asst(minutes_ago, [{"type": "tool_use", "id": tid, "name": name, "input": inp}], usage(40, 120, 8000), "tool_use")

    def result(minutes_ago, tid, content, error=False):
        block = {"type": "tool_result", "tool_use_id": tid, "content": content}
        if error:
            block["is_error"] = True
        add("user", minutes_ago, message={"role": "user", "content": [block]})

    add("user", 50, message={"role": "user", "content": "Arregla el total del carrito: no suma el envío"})
    asst(49.8, [{"type": "text", "text": "Voy a leer **src/carrito.rs** primero."}], usage(1200, 80, 2000))
    tool(49.5, "t1", "Read", {"file_path": f"{cwd}/src/carrito.rs"})
    result(49.4, "t1", "pub fn total(items: &[u32]) -> u32 { items.iter().sum() }")
    tool(48, "t2", "Edit", {"file_path": f"{cwd}/src/carrito.rs", "old_string": "sum()", "new_string": "sum::<u32>() + envio"})
    result(47.5, "t2", "ok")
    tool(46, "t3", "Bash", {"command": "cargo test"})
    result(44, "t3", "error: 1 test failed\ncarrito::total_con_envio", error=True)
    tool(43, "t4", "Edit", {"file_path": f"{cwd}/src/carrito.rs", "old_string": "envio", "new_string": "ENVIO"})
    result(42.8, "t4", "ok")
    tool(42, "t5", "Bash", {"command": "cargo test"})
    result(40, "t5", "test result: ok. 3 passed")
    asst(
        39.5,
        [{"type": "text", "text": "Listo: `total()` ahora suma el envío.\n\n```rust\npub fn total(items: &[u32]) -> u32 {\n    items.iter().sum::<u32>() + ENVIO\n}\n```\n\nLos 3 tests pasan."}],
        usage(300, 400, 12000),
        "end_turn",
    )
    add("system", 39.4, subtype="turn_duration")
    add("user", 20, message={"role": "user", "content": "¿Y los cupones de descuento?"})
    tool(19.5, "t6", "Grep", {"pattern": "cupon"})
    result(19.3, "t6", "src/descuentos.rs:3: pub fn aplicar_cupon")
    asst(18, [{"type": "text", "text": "Están en **src/descuentos.rs**; `aplicar_cupon` se llama después de `total()`."}], usage(200, 250, 15000), "end_turn")
    add("system", 17.9, subtype="turn_duration")
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        for line in lines:
            f.write(json.dumps(line, ensure_ascii=False) + "\n")
    return 0


def main():
    if len(sys.argv) < 3 or sys.argv[1] not in ("check", "transcript"):
        print(__doc__)
        return 2
    return {"check": check, "transcript": transcript}[sys.argv[1]](sys.argv[2:])


if __name__ == "__main__":
    sys.exit(main())
