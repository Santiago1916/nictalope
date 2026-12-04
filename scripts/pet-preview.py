#!/usr/bin/env python3
"""Valida y dibuja una hoja de vista previa de un sprite de mascota (assets/pets/<nombre>.toml).

Uso: python3 scripts/pet-preview.py assets/pets/<nombre>.toml [salida.png]

Solo usa la biblioteca estándar. Revisa el formato (24x24, colores, parches, ojos que se pueden
mover) igual que el test `every_sprite_file_follows_the_format`, y dibuja cada pose para mirarla
sin compilar la app.

Columnas de la hoja, de izquierda a derecha:
  base | parpadeo | bostezo | paso 1..4 | parte 1..n | mira izq. | mira der. | mira arriba | mira abajo | espejada
Filas: fondo oscuro, fondo claro, y abajo el tamaño real aproximado (3 px de pantalla por pixel).
Sale con código 1 si hay errores de formato.
"""
import re
import struct
import sys
import zlib
from pathlib import Path


# ------------------------------------------------------------------ TOML (el subconjunto del formato)

def parse(text):
    root, cur = {}, None
    cur = root
    lines = text.split("\n")
    i = 0
    while i < len(lines):
        line = lines[i]
        s = line.strip()
        i += 1
        if not s or s.startswith("#"):
            continue
        m = re.fullmatch(r"\[\[(\w+)\]\]", s)
        if m:
            cur = {}
            root.setdefault(m.group(1), []).append(cur)
            continue
        m = re.fullmatch(r"\[(\w+)\]", s)
        if m:
            cur = {}
            root[m.group(1)] = cur
            continue
        m = re.fullmatch(r"(\w+)\s*=\s*(.*)", s)
        if not m:
            raise ValueError(f"línea {i}: no se entiende: {line!r}")
        key, val = m.group(1), m.group(2)
        if val.startswith("'''"):
            body = []
            rest = val[3:]
            if rest:
                if rest.endswith("'''"):
                    cur[key] = rest[:-3]
                    continue
                body.append(rest)
            while True:
                if i >= len(lines):
                    raise ValueError(f"'{key}': falta cerrar '''")
                l = lines[i]
                i += 1
                if l.rstrip().endswith("'''"):
                    tail = l.rstrip()[:-3]
                    if tail:
                        body.append(tail)
                    break
                body.append(l)
            cur[key] = "\n".join(body)
        elif val.startswith('"'):
            cur[key] = val.split('"')[1]
        elif val in ("true", "false"):
            cur[key] = val == "true"
        else:
            val = val.split("#")[0].strip()
            cur[key] = float(val) if "." in val else int(val)
    return root


def rows_of(text):
    rows = text.split("\n")
    while rows and rows[-1].strip() == "":
        rows.pop()
    return rows


# ------------------------------------------------------------------ modelo

EYE_WHITE, PUPILS = "E", "PH"


def apply(grid, patch):
    g = [r[:] for r in grid]
    at = patch["at"]
    for k, row in enumerate(rows_of(patch["rows"])):
        for c, ch in enumerate(row):
            if ch != " ":
                g[at + k][c] = ch
    return g


def components(grid):
    seen, comps = set(), []
    for r, row in enumerate(grid):
        for c, ch in enumerate(row):
            if ch in PUPILS and (r, c) not in seen:
                stack, comp = [(r, c)], []
                seen.add((r, c))
                while stack:
                    y, x = stack.pop()
                    comp.append((y, x))
                    for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
                        ny, nx = y + dy, x + dx
                        if 0 <= ny < len(grid) and 0 <= nx < len(grid[ny]) and (ny, nx) not in seen and grid[ny][nx] in PUPILS:
                            seen.add((ny, nx))
                            stack.append((ny, nx))
                comps.append(comp)
    return comps


def can_shift(grid, comp, dy, dx):
    for y, x in comp:
        ny, nx = y + dy, x + dx
        if not (0 <= ny < len(grid) and 0 <= nx < len(grid[ny])):
            return False
        if grid[ny][nx] not in EYE_WHITE + PUPILS:
            return False
    return True


def look(grid, dy, dx):
    """Lo mismo que hace el motor: mueve cada pupila (con su brillo) si cabe entera en el blanco."""
    g = [r[:] for r in grid]
    for comp in components(grid):
        for sy, sx in ((dy, dx), (0, dx), (dy, 0), (0, 0)):
            if can_shift(grid, comp, sy, sx):
                break
        cells = [(y, x, grid[y][x]) for y, x in comp]
        for y, x, _ in cells:
            g[y][x] = EYE_WHITE
        for y, x, ch in cells:
            g[y + sy][x + sx] = ch
    return g


def validate(data, name, builtin=True):
    errs, warns = [], []
    if data.get("name") != name:
        errs.append(f"name = {data.get('name')!r} no coincide con el archivo ({name!r})")
    colors = data.get("colors", {})
    for k, v in colors.items():
        if len(k) != 1 or k in ". ":
            errs.append(f"color {k!r}: la clave debe ser un solo caracter (ni '.' ni espacio)")
        if not re.fullmatch(r"#[0-9a-fA-F]{6}", str(v)):
            errs.append(f"color {k!r}: {v!r} no es #rrggbb")
    frame = rows_of(data.get("frame", ""))
    if not frame:
        errs.append("falta frame")
        return errs, warns, None
    w, h = len(frame[0]), len(frame)
    for r, row in enumerate(frame):
        if len(row) != w:
            errs.append(f"frame fila {r}: mide {len(row)}, la primera mide {w}")
        for c, ch in enumerate(row):
            if ch != "." and ch not in colors:
                errs.append(f"frame fila {r} col {c}: {ch!r} sin color")
    if builtin and (w, h) != (24, 24):
        errs.append(f"frame mide {w}x{h}; las integradas miden 24x24")
    grid = [list(r.ljust(w, ".")) for r in frame]

    def check_patch(label, p):
        if not isinstance(p, dict) or "at" not in p or "rows" not in p:
            errs.append(f"{label}: necesita at y rows")
            return False
        rows = rows_of(p["rows"])
        if p["at"] + len(rows) > h:
            errs.append(f"{label}: at={p['at']} + {len(rows)} filas se pasa del alto ({h})")
            return False
        for k, row in enumerate(rows):
            if len(row) > w:
                errs.append(f"{label} fila {k}: mide {len(row)}, más que el ancho ({w})")
            for c, ch in enumerate(row):
                if ch not in " ." and ch not in colors:
                    errs.append(f"{label} fila {k} col {c}: {ch!r} sin color")
        return True

    floats = bool(data.get("floats", False))
    blink = data.get("blink")
    if blink is None:
        errs.append("falta [blink]")
    elif check_patch("blink", blink):
        g = apply(grid, blink)
        if any(ch in EYE_WHITE + PUPILS for row in g for ch in row):
            errs.append("blink: quedan E/P/H a la vista; el parpadeo debe tapar los ojos enteros")
    yawn = data.get("yawn")
    if yawn is None:
        (errs if builtin else warns).append("falta [yawn]")
    elif check_patch("yawn", yawn):
        g = apply(grid, yawn)
        if any(ch in PUPILS for row in g for ch in row):
            warns.append("yawn: se ven pupilas; al bostezar los ojos van cerrados")
    walk = data.get("walk", [])
    if not floats and builtin and len(walk) != 4:
        errs.append(f"walk: hacen falta 4 pasos ([[walk]]), hay {len(walk)}")
    for i, p in enumerate(walk):
        check_patch(f"walk {i + 1}", p)
    part = data.get("part", [])
    if builtin and not 2 <= len(part) <= 4:
        errs.append(f"part: hacen falta de 2 a 4 cuadros ([[part]]), hay {len(part)}")
    for i, p in enumerate(part):
        check_patch(f"part {i + 1}", p)
    if data.get("part_mode", "fidget") not in ("fidget", "loop"):
        errs.append("part_mode: fidget o loop")
    if builtin:
        comps = components(grid)
        if not any(ch == EYE_WHITE for row in grid for ch in row) or not comps:
            errs.append("ojos: faltan E (blanco) y P (pupila)")
        for comp in comps:
            if not (can_shift(grid, comp, 0, 1) and can_shift(grid, comp, 0, -1)):
                errs.append(f"ojos: la pupila en {comp[0]} no puede moverse 1 pixel a cada lado dentro del blanco")
            if not (can_shift(grid, comp, 1, 0) or can_shift(grid, comp, -1, 0)):
                warns.append(f"ojos: la pupila en {comp[0]} no puede mirar arriba ni abajo")
    if not floats and all(ch == "." for ch in grid[-1]):
        errs.append("la última fila está vacía: los pies deben tocar el suelo (o floats = true)")
    cols = [c for row in grid for c, ch in enumerate(row) if ch != "."]
    if cols:
        center = (min(cols) + max(cols)) / 2
        if abs(center - (w - 1) / 2) > 2:
            warns.append(f"el dibujo no está centrado (centro en la columna {center:.1f})")
    return errs, warns, grid


# ------------------------------------------------------------------ PNG

def hex_rgb(h):
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


def write_png(path, width, height, px):
    raw = b"".join(b"\x00" + bytes(px[y * width * 3:(y + 1) * width * 3]) for y in range(height))

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
    Path(path).write_bytes(png)


def sheet(data, grid, out):
    colors = {k: hex_rgb(v) for k, v in data["colors"].items()}
    frames = [grid]
    blink = data.get("blink")
    frames.append(apply(grid, blink) if blink else grid)
    yawn = data.get("yawn")
    frames.append(apply(grid, yawn) if yawn else grid)
    for p in data.get("walk", []):
        frames.append(apply(grid, p))
    for p in data.get("part", []):
        frames.append(apply(grid, p))
    frames += [look(grid, 0, -1), look(grid, 0, 1), look(grid, -1, 0), look(grid, 1, 0)]
    frames.append([row[::-1] for row in grid])
    h, w = len(grid), len(grid[0])
    big, pad = 8, 6
    cell_w, cell_h = w * big + pad * 2, h * big + pad * 2
    small = 3
    width = cell_w * len(frames)
    height = cell_h * 2 + h * small + pad * 2
    bgs = [(24, 24, 24), (236, 236, 232)]
    px = bytearray(width * height * 3)

    def put(x, y, c):
        i = (y * width + x) * 3
        px[i:i + 3] = bytes(c)

    for y in range(height):
        for x in range(width):
            put(x, y, bgs[0] if y < cell_h or y >= cell_h * 2 else bgs[1])
    for fi, f in enumerate(frames):
        for band in range(2):
            ox, oy = fi * cell_w + pad, band * cell_h + pad
            for r in range(h):
                for c in range(w):
                    ch = f[r][c]
                    if ch in colors:
                        for yy in range(big):
                            for xx in range(big):
                                put(ox + c * big + xx, oy + r * big + yy, colors[ch])
            # separador entre columnas
            for y in range(band * cell_h, band * cell_h + cell_h):
                put(fi * cell_w, y, (90, 90, 90))
    # tamaño real: la base, el parpadeo y los pasos, uno al lado del otro
    oy = cell_h * 2 + pad
    for fi, f in enumerate(frames):
        ox = pad + fi * (w * small + 8)
        if ox + w * small >= width:
            break
        for r in range(h):
            for c in range(w):
                ch = f[r][c]
                if ch in colors:
                    for yy in range(small):
                        for xx in range(small):
                            put(ox + c * small + xx, oy + r * small + yy, colors[ch])
    write_png(out, width, height, px)
    return len(frames)


def main():
    path = Path(sys.argv[1])
    out = sys.argv[2] if len(sys.argv) > 2 else str(path.with_suffix(".png"))
    data = parse(path.read_text())
    errs, warns, grid = validate(data, path.stem)
    for w_ in warns:
        print("aviso:", w_)
    for e in errs:
        print("ERROR:", e)
    if grid is not None and "colors" in data:
        n = sheet(data, grid, out)
        print(f"hoja: {out} ({n} cuadros: base, parpadeo, bostezo, {len(data.get('walk', []))} pasos, "
              f"{len(data.get('part', []))} partes, mira izq/der/arriba/abajo, espejada)")
    sys.exit(1 if errs else 0)


if __name__ == "__main__":
    main()
