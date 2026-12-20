// DrawListBin v1. Offsets and visitor indices are relative to the supplied view.
// Keep the underlying bytes immutable while using a DrawListView.
const ROOT = 0, STRINGS = 1, COLORS = 2, PAINTS = 3, STYLES = 4, EFFECTS = 5;
const CLIPS = 6, MARKERS = 7, GROUPS = 8, ITEMS = 9, COMMANDS = 10;
const GEOMETRY = 11, RUNS = 12, EDGES = 13;
const NONE = 0xffffffff;
const strides = [1, 0, 32, 40, 0, 0, 0, 0, 32, 0, 8, 8, 28, 0];
const arity = [2, 2, 4, 6, 5, 0];
const roles = ["depth", "node", "edge", "edge-label", "cluster", "note", "activation", "annotation"];
const operations = ["moveTo", "lineTo", "quadTo", "cubicTo", "arcTo", "close"];
const genericFonts = ["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui"];
const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

export const DEFAULT_MATERIALIZATION_BYTES = 64 * 1024 * 1024;

export interface DrawListMaterializationOptions {
  /** Estimated expanded bytes including every use of shared resources. Defaults to 64 MiB. */
  maxMaterializedBytes?: number;
}

function check(ok: boolean): asserts ok {
  if (!ok) throw new RangeError("Invalid DrawListBin v1");
}

// DrawList's positive() checks canonical_number, which snaps magnitudes
// below SVG_INTEGER_SNAP_EPS to zero. Nonnegative fields retain subnormals.
function positive(value: number) {
  return value >= 1e-6 && Number.isFinite(value);
}

// Validate the pool without materializing JS strings. Every entry must start
// and end at a scalar boundary, including empty strings between two entries.
function validateUtf8(bytes: Uint8Array, start: number, end: number) {
  for (let i = start; i < end;) {
    const lead = bytes[i++];
    if (lead < 128) continue;
    check(lead >= 0xc2 && lead <= 0xf4);
    const trailing = lead < 0xe0 ? 1 : lead < 0xf0 ? 2 : 3;
    check(i + trailing <= end);
    const second = bytes[i];
    if (lead === 0xe0) check(second >= 0xa0);
    if (lead === 0xed) check(second < 0xa0);
    if (lead === 0xf0) check(second >= 0x90);
    if (lead === 0xf4) check(second < 0x90);
    for (let j = 0; j < trailing; j++) check((bytes[i++] & 0xc0) === 0x80);
  }
}

export function openDrawList(bytes: Uint8Array): DrawListView {
  return new DrawListView(bytes);
}

export class DrawListView {
  readonly data: DataView;
  private readonly bytes: Uint8Array;
  private readonly offsets: number[] = [];
  private readonly base: number[] = [];
  private readonly count: number[] = [];
  private readonly strings: string[] = [];

  constructor(bytes: Uint8Array) {
    this.bytes = bytes;
    this.data = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.directory();
    this.validate();
  }

  private u(at: number) { return this.data.getUint32(at, true); }
  private f(at: number) { return this.data.getFloat64(at, true); }

  private directory() {
    const prefix = 32 + 16 * strides.length;
    check(this.data.byteLength >= prefix && this.u(0) === 0x424c444d);
    check(this.u(4) === 0x00200001 && this.u(8) === 1 && this.u(12) === 0);
    check(this.u(16) === this.data.byteLength && this.u(20) === strides.length);
    check(this.u(24) === 32 && this.u(28) === 0);
    let next = prefix;
    // Products of u32 counts by a fixed stride are exact in JS. Avoid
    // bitwise alignment, which would silently wrap offsets above 2 GiB.
    for (let s = 0; s < strides.length; s++) {
      const entry = 32 + 16 * s;
      const start = this.u(entry + 4);
      const length = this.u(entry + 8);
      const count = this.u(entry + 12);
      check(this.u(entry) === s + 1 && start === next);
      const end = start + length;
      next = Math.ceil(end / 8) * 8;
      check(next <= this.data.byteLength);
      for (let p = end; p < next; p++) check(this.bytes[p] === 0);
      this.count.push(count);
      this.offsets.push(start);
      if (strides[s]) {
        check(s === ROOT ? count === 1 && length >= 68 : length === count * strides[s]);
        this.base.push(start);
      } else {
        const base = start + 4 * (count + 1);
        check(base <= end && this.u(start) === 0);
        this.base.push(base);
        let previous = base;
        for (let i = 1; i <= count; i++) {
          const current = base + this.u(start + i * 4);
          check(previous <= current && current <= end);
          if (s === STRINGS) validateUtf8(this.bytes, previous, current);
          previous = current;
        }
        check(previous === end);
      }
    }
    check(next === this.data.byteLength);
  }

  private at(section: number, id: number) {
    return this.base[section] + (strides[section] ? strides[section] * id : this.u(this.offsets[section] + 4 * id));
  }

  private ref(section: number, id: number, optional = false) {
    check(id < this.count[section] || (optional && id === NONE));
  }

  private numbers(p: number, count: number) {
    for (let i = 0; i < count; i++) check(Number.isFinite(this.f(p + i * 8)));
  }

  private validateBox(p: number, viewBox = false) {
    const width = this.f(p + 16), height = this.f(p + 24);
    check(viewBox ? positive(width) && positive(height) : width >= 0 && height >= 0);
    check(Number.isFinite(this.f(p) + width) && Number.isFinite(this.f(p + 8) + height));
  }

  private unit(p: number) {
    check(this.f(p) >= 0 && this.f(p) <= 1);
  }

  private zero(start: number, end: number) {
    for (let i = start; i < end; i++) check(this.bytes[i] === 0);
  }

  private validateResources() {
    for (let i = 0; i < this.count[COLORS]; i++) {
      const p = this.at(COLORS, i);
      for (let j = p; j < p + 24; j += 8) check(this.f(j) >= 0 && this.f(j) <= 255);
      this.unit(p + 24);
    }
    for (let i = 0; i < this.count[PAINTS]; i++) {
      const p = this.at(PAINTS, i);
      this.ref(COLORS, this.u(p), true);
      const stroke = this.u(p + 4);
      if (stroke === NONE) {
        this.zero(p + 8, p + 40);
        continue;
      }
      this.ref(COLORS, stroke);
      const flags = this.u(p + 8);
      check(flags < 32 && (flags & 3) < 3 && (flags & 12) < 12 && this.u(p + 12) === 0);
      this.numbers(p + 16, 3);
      check(this.f(p + 16) >= 0 && this.f(p + 24) >= 0 && this.f(p + 32) >= 0);
      if (!(flags & 16)) this.zero(p + 24, p + 40);
    }
    for (let i = 0; i < this.count[STYLES]; i++) {
      const p = this.at(STYLES, i), end = this.at(STYLES, i + 1);
      check(p + 24 <= end && p + 24 + 8 * this.u(p + 12) === end);
      this.ref(COLORS, this.u(p));
      const weight = this.u(p + 4);
      check(weight === NONE || (weight >= 1 && weight <= 1000));
      check(this.u(p + 8) < 3 && positive(this.f(p + 16)));
      for (let j = p + 24; j < end; j += 8) {
        if (this.u(j) === 0) this.ref(STRINGS, this.u(j + 4));
        else check(this.u(j) === 1 && this.u(j + 4) < genericFonts.length);
      }
    }
    for (let i = 0; i < this.count[EFFECTS]; i++) {
      const p = this.at(EFFECTS, i), end = this.at(EFFECTS, i + 1);
      const flags = this.u(p);
      const opacity = p + 4 + ((flags & 1) ? 48 : 0);
      const clip = opacity + ((flags & 2) ? 8 : 0);
      check(flags < 8 && clip + ((flags & 4) ? 32 : 0) === end);
      if (flags & 1) this.numbers(p + 4, 6);
      if (flags & 2) this.unit(opacity);
      if (flags & 4) this.validateBox(clip);
    }
    for (let i = 0; i < this.count[CLIPS]; i++) {
      const p = this.at(CLIPS, i), end = this.at(CLIPS, i + 1);
      const kind = this.u(p);
      if (kind < 2) {
        check(p + (kind ? 84 : 44) === end);
        this.validateBox(p + 4);
        this.numbers(p + 36, kind ? 6 : 1);
        if (!kind) check(this.f(p + 36) >= 0);
      } else {
        check(kind === 2 && p + 48 <= end && this.u(p + 4) <= 1);
        const circles = p + 48 + 32 * this.u(p + 8);
        check(circles + 24 * this.u(p + 12) === end);
        this.numbers(p + 16, (end - p - 16) / 8);
        for (let j = p + 16; j < circles; j += 32) {
          check(this.f(j) < this.f(j + 16) && this.f(j + 8) < this.f(j + 24));
        }
        for (let j = circles; j < end; j += 24) check(positive(this.f(j + 16)));
      }
    }
  }

  private validateCommands() {
    let geometry = 0;
    for (let i = 0; i < this.count[COMMANDS]; i++) {
      const p = this.at(COMMANDS, i), tag = this.u(p);
      const op = tag & 255;
      check(op <= 5 && (op === 4 ? tag < 1024 : tag === op));
      check(this.u(p + 4) === geometry);
      if (op === 4) {
        const arc = this.at(GEOMETRY, geometry);
        check(this.f(arc) >= 0 && this.f(arc + 8) >= 0);
      }
      geometry += arity[op];
    }
    check(geometry === this.count[GEOMETRY]);
    this.numbers(this.base[GEOMETRY], geometry);
  }

  private pathEnd(start: number, count: number) {
    check(count > 0 && start + count <= this.count[COMMANDS]);
    check(this.u(this.at(COMMANDS, start)) === 0);
    return start + count;
  }

  private validateMarkers() {
    let command = 0;
    for (let i = 0; i < this.count[MARKERS]; i++) {
      const p = this.at(MARKERS, i), end = this.at(MARKERS, i + 1);
      check(p + 44 <= end);
      const flags = this.u(p);
      check(flags < 128 && (flags & 6) !== 6 && (flags & 24) !== 24 && this.u(p + 4) === command);
      this.numbers(p + 8, 4);
      check(positive(this.f(p + 24)) && positive(this.f(p + 32)));
      let parts = p + 40;
      if (flags & 64) {
        this.validateBox(parts, true);
        parts += 32;
      }
      if ((flags & 6) === 4) {
        this.numbers(parts, 1);
        parts += 8;
      }
      const count = this.u(parts);
      check(count > 0 && parts + 4 + count * 8 === end);
      for (let j = parts + 4; j < end; j += 8) {
        this.ref(PAINTS, this.u(j));
        command = this.pathEnd(command, this.u(j + 4));
      }
    }
    return command;
  }

  private validateMarkerRef(id: number) {
    check(id === NONE || id < this.u(this.base[ROOT] + 64));
  }

  private validateEdges() {
    check(this.count[EDGES] > 0);
    const slots = this.at(EDGES, 0), end = this.at(EDGES, 1);
    check((end - slots) % 4 === 0);
    for (let p = slots; p < end; p += 4) {
      const id = this.u(p);
      if (id === NONE) continue;
      this.ref(CLIPS, id);
      check(this.u(this.at(CLIPS, id)) === 0);
    }
    for (let i = 1; i < this.count[EDGES]; i++) {
      const start = this.at(EDGES, i), stop = this.at(EDGES, i + 1);
      check((stop - start) % 16 === 0);
      for (let p = start; p < stop; p += 16) {
        const slot = slots + 4 * this.u(p);
        check(slot < end && this.u(slot) !== NONE);
        this.ref(COLORS, this.u(p + 4));
        this.validateMarkerRef(this.u(p + 8));
        this.validateMarkerRef(this.u(p + 12));
      }
    }
  }

  private validate() {
    const root = this.base[ROOT];
    this.ref(STRINGS, this.u(root));
    this.ref(STRINGS, this.u(root + 4), true);
    this.ref(STRINGS, this.u(root + 8), true);
    this.ref(COLORS, this.u(root + 12), true);
    this.validateBox(root + 16, true);
    this.numbers(root + 48, 2);
    check(positive(this.f(root + 48)) && positive(this.f(root + 56)));
    const slots = this.u(root + 64);
    check(68 + 4 * slots === this.u(40));
    let definitions = 0;
    for (let i = 0; i < slots; i++) {
      const id = this.u(root + 68 + i * 4);
      check(id <= definitions);
      if (id === definitions) definitions++;
    }
    check(definitions === this.count[MARKERS]);
    this.validateResources();
    this.validateCommands();
    this.validateEdges();
    let command = this.validateMarkers();
    let item = 0, run = 0, edge = 1;
    for (let i = 0; i < this.count[GROUPS]; i++) {
      const g = this.at(GROUPS, i), flags = this.u(g);
      check(flags < 16);
      this.ref(STRINGS, this.u(g + 4), true);
      this.ref(EFFECTS, this.u(g + 8), true);
      for (let p = g + 12; p < g + 24; p += 4) {
        if (flags & 8) this.ref(STRINGS, this.u(p), true);
        else check(this.u(p) === NONE);
      }
      const stop = item + this.u(g + 28);
      check(this.u(g + 24) === item && stop <= this.count[ITEMS]);
      for (; item < stop; item++) {
        const p = this.at(ITEMS, item), end = this.at(ITEMS, item + 1);
        check(p + 8 <= end);
        const kind = this.u(p), id = this.u(p + 4);
        check(kind < 8);
        this.ref(kind < 6 ? PAINTS : STYLES, id);
        if ((flags & 7) === 2 && this.count[EDGES] > 1) {
          check(edge < this.count[EDGES]);
          if (this.at(EDGES, edge) !== this.at(EDGES, edge + 1)) {
            check((kind === 4 || kind === 5) && this.u(this.at(PAINTS, id) + 4) !== NONE);
          }
          edge++;
        }
        if (kind < 4) {
          const n = (end - p - 8) / 8;
          if (kind === 0) {
            check(n === 5 && this.f(p + 40) >= 0);
            this.validateBox(p + 8);
          } else if (kind === 1) check(n === 3 && positive(this.f(p + 24)));
          else if (kind === 2) check(n === 4 && positive(this.f(p + 24)) && positive(this.f(p + 32)));
          else check(n >= 6 && n % 2 === 0);
          this.numbers(p + 8, n);
        } else if (kind < 6) {
          check(p + 24 <= end && (end - p) % 4 === 0 && this.u(p + 8) === command);
          command = this.pathEnd(command, this.u(p + 12));
          this.validateMarkerRef(this.u(p + 16));
          this.validateMarkerRef(this.u(p + 20));
          if (kind === 5) check(p + 28 <= end);
          for (let j = p + 24; j < end; j += 4) {
            const id = this.u(j);
            this.ref(CLIPS, id);
            check((this.u(this.at(CLIPS, id)) === 2) === (kind === 5 && j === p + 24));
          }
        } else {
          check(p + 20 <= end && this.u(p + 8) === run);
          const count = this.u(p + 12), text = this.u(p + 16);
          check(text < 64 && (text & 3) < 3 && (text & 12) < 12);
          check(kind === 6 ? count === 1 && !(text & 16) : count > 0);
          const bounds = p + 20 + ((text & 16) ? 8 : 0);
          check(bounds + ((text & 32) ? 32 : 0) === end);
          if (text & 16) check(positive(this.f(p + 20)));
          if (text & 32) this.validateBox(bounds);
          run += count;
          check(run <= this.count[RUNS]);
        }
      }
    }
    check(command === this.count[COMMANDS] && run === this.count[RUNS]);
    check(item === this.count[ITEMS] && edge === this.count[EDGES]);
    for (let i = 0; i < run; i++) {
      const p = this.at(RUNS, i);
      this.ref(STRINGS, this.u(p));
      this.numbers(p + 4, 3);
    }
  }

  /** Resolve a pool id once, preserving a leading U+FEFF. */
  string(id: number): string {
    check(Number.isInteger(id) && id >= 0 && id < this.count[STRINGS]);
    return this.strings[id] ??= decoder.decode(this.bytes.subarray(this.at(STRINGS, id), this.at(STRINGS, id + 1)));
  }

  /** Numeric handles are stable for the lifetime of the view. Absent ids are 0xffffffff. */
  forEachGroup(visit: (group: number, role: number, id: number, effects: number, offset: number) => void) {
    for (let i = 0; i < this.count[GROUPS]; i++) {
      const p = this.at(GROUPS, i);
      visit(i, this.u(p) & 7, this.u(p + 4), this.u(p + 8), p);
    }
  }

  /** Offset addresses the item tag in data. The payload follows tag and paint/style id. */
  forEachItem(group: number, visit: (item: number, kind: number, paintOrStyle: number, offset: number, end: number) => void) {
    check(Number.isInteger(group) && group >= 0 && group < this.count[GROUPS]);
    const g = this.at(GROUPS, group);
    const start = this.u(g + 24), stop = start + this.u(g + 28);
    for (let i = start; i < stop; i++) {
      const p = this.at(ITEMS, i);
      visit(i, this.u(p), this.u(p + 4), p, this.at(ITEMS, i + 1));
    }
  }

  private itemOffset(item: number) {
    check(Number.isInteger(item) && item >= 0 && item < this.count[ITEMS]);
    return this.at(ITEMS, item);
  }

  /** Read arity consecutive little-endian doubles at geometryOffset.
   * Arc flag bits 0 and 1 mean largeArc and clockwise respectively. */
  forEachPathCommand(item: number, visit: (opcode: number, flags: number, geometryOffset: number, arity: number) => void) {
    const p = this.itemOffset(item);
    if (this.u(p) !== 4 && this.u(p) !== 5) return;
    const start = this.u(p + 8), stop = start + this.u(p + 12);
    for (let i = start; i < stop; i++) {
      const c = this.at(COMMANDS, i), op = this.bytes[c];
      visit(op, this.bytes[c + 1], this.at(GEOMETRY, this.u(c + 4)), arity[op]);
    }
  }

  /** Both Text and TextRuns use positioned run records. */
  forEachTextRun(item: number, visit: (stringId: number, x: number, y: number, dy: number) => void) {
    const p = this.itemOffset(item);
    if (this.u(p) < 6) return;
    const start = this.u(p + 8), stop = start + this.u(p + 12);
    for (let i = start; i < stop; i++) {
      const r = this.at(RUNS, i);
      visit(this.u(r), this.f(r + 4), this.f(r + 12), this.f(r + 20));
    }
  }

  private optionalString(id: number) { return id === NONE ? null : this.string(id); }
  private index(id: number) { return id === NONE ? null : id; }
  private point(p: number) { return [this.f(p), this.f(p + 8)]; }
  private box(p: number) {
    return { x: this.f(p), y: this.f(p + 8), width: this.f(p + 16), height: this.f(p + 24) };
  }
  private transform(p: number) {
    return { columns: [this.point(p), this.point(p + 16)], translation: this.point(p + 32) };
  }
  private color(id: number) {
    const p = this.at(COLORS, id);
    return { red: this.f(p), green: this.f(p + 8), blue: this.f(p + 16), alpha: this.f(p + 24) };
  }
  private optionalColor(id: number) { return id === NONE ? null : this.color(id); }

  private paint(id: number) {
    const p = this.at(PAINTS, id), flags = this.u(p + 8);
    const cap = flags & 3, join = (flags >> 2) & 3;
    return {
      fill: this.optionalColor(this.u(p)),
      stroke: this.u(p + 4) === NONE ? null : {
        color: this.color(this.u(p + 4)),
        width: this.f(p + 16),
        dash: flags & 16 ? this.point(p + 24) : null,
        ...(cap && { lineCap: cap === 1 ? "round" : "square" }),
        ...(join && { lineJoin: join === 1 ? "round" : "bevel" }),
      },
    };
  }

  private style(id: number) {
    const p = this.at(STYLES, id);
    const families = [];
    for (let j = p + 24; j < this.at(STYLES, id + 1); j += 8) {
      const name = this.u(j + 4);
      families.push(this.u(j) ? { kind: "generic", name: genericFonts[name] } : { kind: "named", name: this.string(name) });
    }
    return {
      families, size: this.f(p + 16), weight: this.index(this.u(p + 4)),
      style: ["normal", "italic", "oblique"][this.u(p + 8)], fill: this.color(this.u(p)),
    };
  }

  private effects(id: number) {
    if (id === NONE) return null;
    const p = this.at(EFFECTS, id), flags = this.u(p);
    const opacity = p + 4 + ((flags & 1) ? 48 : 0);
    return {
      transform: flags & 1 ? this.transform(p + 4) : null,
      opacity: flags & 2 ? this.f(opacity) : null,
      clip: flags & 4 ? this.box(opacity + ((flags & 2) ? 8 : 0)) : null,
    };
  }

  private commands(start: number, count: number) {
    const commands = [];
    for (let i = start; i < start + count; i++) {
      const c = this.at(COMMANDS, i), opcode = this.bytes[c], flags = this.bytes[c + 1];
      const op = operations[opcode], p = this.at(GEOMETRY, this.u(c + 4));
      switch (opcode) {
        case 0: case 1: commands.push({ op, end: this.point(p) }); break;
        case 2: commands.push({ op, control: this.point(p), end: this.point(p + 16) }); break;
        case 3: commands.push({ op, control1: this.point(p), control2: this.point(p + 16), end: this.point(p + 32) }); break;
        case 4:
          commands.push({
            op, radii: this.point(p), xAxisRotationDeg: this.f(p + 16),
            largeArc: !!(flags & 1), clockwise: !!(flags & 2), end: this.point(p + 24),
          });
          break;
        case 5: commands.push({ op }); break;
      }
    }
    return commands;
  }

  private marker(id: number) {
    const p = this.at(MARKERS, id), flags = this.u(p);
    const angle = p + 40 + ((flags & 64) ? 32 : 0);
    const orientation = (flags >> 1) & 3, overflow = (flags >> 3) & 3;
    const parts = angle + (orientation === 2 ? 8 : 0);
    const paths = [];
    let start = this.u(p + 4);
    for (let j = parts + 4; j < this.at(MARKERS, id + 1); j += 8) {
      const count = this.u(j + 4);
      paths.push({ commands: this.commands(start, count), paint: this.paint(this.u(j)) });
      start += count;
    }
    return {
      viewBox: flags & 64 ? this.box(p + 40) : null,
      reference: this.point(p + 8), width: this.f(p + 24), height: this.f(p + 32),
      units: flags & 1 ? "strokeWidth" : "userSpaceOnUse",
      orient: orientation === 2 ? { angle: this.f(angle) } : orientation ? "auto-start-reverse" : "auto",
      roundStroke: !!(flags & 32), ...paths[0],
      ...(paths.length > 1 && { extraParts: paths.slice(1) }),
      ...(overflow && { overflowVisible: overflow === 2 }),
    };
  }

  private clipRect(p: number) {
    return { min: this.point(p), max: this.point(p + 16) };
  }

  private window(id: number) {
    const p = this.at(CLIPS, id), circles = p + 48 + 32 * this.u(p + 8);
    const cutouts = [], circleCutouts = [];
    for (let j = p + 48; j < circles; j += 32) cutouts.push(this.clipRect(j));
    for (let j = circles; j < this.at(CLIPS, id + 1); j += 24) {
      circleCutouts.push({ center: this.point(j), radius: this.f(j + 16) });
    }
    return {
      frame: this.clipRect(p + 16), cutouts, separateMarkers: !!this.u(p + 4),
      ...(circleCutouts.length && { circleCutouts }),
    };
  }

  private item<T>(item: number, pathCommands: (item: number, offset: number) => T) {
    const p = this.at(ITEMS, item), stop = this.at(ITEMS, item + 1);
    const tag = this.u(p), id = this.u(p + 4);
    if (tag >= 6) {
      const flags = this.u(p + 16);
      const shared = {
        anchor: ["start", "middle", "end"][flags & 3],
        baseline: ["alphabetic", "central", "middle"][(flags >> 2) & 3],
        style: this.style(id),
        reservedBounds: flags & 32 ? this.box(stop - 32) : null,
      };
      const runs: { text: string; position: number[]; dy: number }[] = [];
      this.forEachTextRun(item, (text, x, y, dy) => runs.push({ text: this.string(text), position: [x, y], dy }));
      if (tag === 6) return { kind: "text" as const, ...runs[0], ...shared };
      return { kind: "textRuns" as const, runs, ...shared, textLength: flags & 16 ? this.f(p + 20) : null };
    }
    const paint = this.paint(id);
    if (tag === 0) return { kind: "rect" as const, bounds: this.box(p + 8), radius: this.f(p + 40), paint };
    if (tag === 1) return { kind: "circle" as const, center: this.point(p + 8), radius: this.f(p + 24), paint };
    if (tag === 2) return { kind: "ellipse" as const, center: this.point(p + 8), radii: this.point(p + 24), paint };
    if (tag === 3) {
      const points = [];
      for (let j = p + 8; j < stop; j += 16) points.push(this.point(j));
      return { kind: "polygon" as const, points, paint };
    }
    const clips = [];
    for (let j = p + (tag === 5 ? 28 : 24); j < stop; j += 4) {
      const c = this.at(CLIPS, this.u(j)), bounds = this.box(c + 4);
      clips.push(this.u(c) === 0
        ? { kind: "rect", bounds, radius: this.f(c + 36) }
        : { kind: "transformedRect", bounds, transform: this.transform(c + 36) });
    }
    const path = {
      commands: pathCommands(item, p), paint,
      startMarker: this.index(this.u(p + 16)), endMarker: this.index(this.u(p + 20)),
      ...(clips.length && { clips }),
    };
    return tag === 5 ? { kind: "windowedPath" as const, path, window: this.window(this.u(p + 24)) } : { kind: "path" as const, ...path };
  }

  private group<T>(i: number, pathCommands: (item: number, offset: number) => T) {
    const g = this.at(GROUPS, i);
    const items = [];
    const start = this.u(g + 24), end = start + this.u(g + 28);
    for (let j = start; j < end; j++) items.push(this.item(j, pathCommands));
    return {
      id: this.optionalString(this.u(g + 4)), role: roles[this.u(g) & 7],
      effects: this.effects(this.u(g + 8)),
      interaction: this.u(g) & 8 ? {
        href: this.optionalString(this.u(g + 12)), target: this.optionalString(this.u(g + 16)),
        tooltip: this.optionalString(this.u(g + 20)),
      } : null,
      items,
    };
  }

  private edges() {
    const clips = [], paths = [];
    for (let j = this.at(EDGES, 0); j < this.at(EDGES, 1); j += 4) {
      const id = this.u(j);
      if (id === NONE) clips.push(null);
      else {
        const p = this.at(CLIPS, id);
        clips.push({ bounds: this.box(p + 4), radius: this.f(p + 36) });
      }
    }
    for (let i = 1; i < this.count[EDGES]; i++) {
      const row = [];
      for (let p = this.at(EDGES, i); p < this.at(EDGES, i + 1); p += 16) {
        row.push({
          clip: this.u(p), color: this.color(this.u(p + 4)),
          startMarker: this.index(this.u(p + 8)), endMarker: this.index(this.u(p + 12)),
        });
      }
      paths.push(row);
    }
    return { clips, paths };
  }

  // Full objects match Rust's MaterializationBudget. Streaming still decodes groups,
  // text, windows and edge layers, but leaves path commands and marker definitions in MDLB.
  private preflightMaterialization(limit: number, mode: "object" | "stream") {
    if (!Number.isSafeInteger(limit) || limit < 0) throw new RangeError("Invalid maxMaterializedBytes");
    let remaining = limit;
    const charge = (count: number, weight: number) => {
      const bytes = count * weight;
      if (!Number.isSafeInteger(bytes) || bytes < 0 || bytes > remaining) {
        throw new RangeError("DrawListBin materialization budget exceeded");
      }
      remaining -= bytes;
    };
    const string = (id: number) => {
      if (id !== NONE) charge(this.at(STRINGS, id + 1) - this.at(STRINGS, id), 2);
    };
    const style = (id: number) => {
      const p = this.at(STYLES, id);
      const count = this.u(p + 12);
      charge(count, 64);
      for (let j = p + 24; j < p + 24 + count * 8; j += 8) {
        if (this.u(j) === 0) string(this.u(j + 4));
      }
    };
    const clip = (id: number) => {
      const p = this.at(CLIPS, id);
      if (this.u(p) === 2) charge(this.u(p + 8) + this.u(p + 12), 192);
    };
    charge(1, 256);
    charge(this.count[PAINTS] + this.count[STYLES] + this.count[EFFECTS] + this.count[CLIPS], 128);
    charge(this.count[GROUPS], 256);
    charge(this.count[ITEMS], 512);
    charge(this.count[RUNS], 128);
    charge(this.count[EDGES], 64);
    const root = this.base[ROOT];
    for (let j = root; j < root + 12; j += 4) string(this.u(j));
    const slots = mode === "object" ? this.u(root + 64) : 0;
    charge(slots, 256);
    for (let i = 0; i < slots; i++) {
      const p = this.at(MARKERS, this.u(root + 68 + i * 4));
      const flags = this.u(p);
      const parts = p + 40 + ((flags & 64) ? 32 : 0) + ((flags & 6) === 4 ? 8 : 0);
      const count = this.u(parts);
      charge(count, 256);
      for (let j = 0; j < count; j++) charge(this.u(parts + 8 + j * 8), 256);
    }
    for (let i = 0; i < this.count[STYLES]; i++) style(i);
    for (let i = 0; i < this.count[CLIPS]; i++) clip(i);
    for (let i = 0; i < this.count[GROUPS]; i++) {
      const g = this.at(GROUPS, i);
      string(this.u(g + 4));
      for (let j = g + 12; j < g + 24; j += 4) string(this.u(j));
    }
    for (let i = 0; i < this.count[ITEMS]; i++) {
      const p = this.at(ITEMS, i), end = this.at(ITEMS, i + 1);
      const tag = this.u(p);
      if (tag === 3) charge((end - p - 8) / 16, 64);
      if (tag === 4 || tag === 5) {
        if (mode === "object") charge(this.u(p + 12), 256);
        if (tag === 5) clip(this.u(p + 24));
        charge((end - p - (tag === 5 ? 28 : 24)) / 4, 192);
      }
      if (tag >= 6) style(this.u(p + 4));
    }
    for (let i = 0; i < this.count[RUNS]; i++) string(this.u(this.at(RUNS, i)));
    charge((this.at(EDGES, 1) - this.at(EDGES, 0)) / 4, 128);
    for (let i = 1; i < this.count[EDGES]; i++) {
      charge((this.at(EDGES, i + 1) - this.at(EDGES, i)) / 16, 128);
    }
  }

  private header() {
    const p = this.base[ROOT];
    return {
      schemaVersion: 1, family: this.string(this.u(p)),
      viewport: {
        viewBox: this.box(p + 16), width: this.f(p + 48), height: this.f(p + 56),
        canvas: this.optionalColor(this.u(p + 12)),
      },
      metadata: { title: this.optionalString(this.u(p + 4)), description: this.optionalString(this.u(p + 8)) },
    };
  }

  private *groups<T>(pathCommands: (item: number, offset: number) => T) {
    for (let i = 0; i < this.count[GROUPS]; i++) yield this.group(i, pathCommands);
  }

  /**
   * Stream one group at a time. Each path's commands field holds its view and item index for
   * forEachPathCommand(). Request expanded markers when painting directly.
   */
  readDrawing({ maxMaterializedBytes = DEFAULT_MATERIALIZATION_BYTES }: DrawListMaterializationOptions = {}) {
    this.preflightMaterialization(maxMaterializedBytes, "stream");
    return {
      ...this.header(),
      markerCount: this.u(this.base[ROOT] + 64),
      groupCount: this.count[GROUPS],
      groups: this.groups<{ view: DrawListView; item: number }>(item => ({ view: this, item })),
      edgeLayers: this.edges(),
    };
  }

  /** Materialize the complete JSON schema v1 object, including optional-field omissions. */
  toObject({ maxMaterializedBytes = DEFAULT_MATERIALIZATION_BYTES }: DrawListMaterializationOptions = {}) {
    this.preflightMaterialization(maxMaterializedBytes, "object");
    const p = this.base[ROOT];
    const markers = [];
    for (let i = 0; i < this.u(p + 64); i++) markers.push(this.marker(this.u(p + 68 + 4 * i)));
    const groups = Array.from(this.groups((_, offset) =>
      this.commands(this.u(offset + 8), this.u(offset + 12))));
    return { ...this.header(), markers, groups, edgeLayers: this.edges() };
  }
}
