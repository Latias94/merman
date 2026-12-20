import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { openDrawList } from "../src/draw-list-binary.ts";

// Run the real producers in this checkout. No checked-in payloads or SDK build required.
function rust(args: string[]) {
  return execFileSync("cargo", ["test", "--quiet", "--locked", ...args, "--", "--nocapture", "--test-threads=1"], {
    cwd: new URL("../../../", import.meta.url),
    env: { ...process.env, MERMAN_DRAW_LIST_GOLDENS: "1" },
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
}

function samples(stdout: string) {
  return Array.from(stdout.matchAll(/MDLB ([0-9a-f]+) ([^\r\n]+)/g), ([, hex, json]) => ({
    bytes: Buffer.from(hex, "hex"), json, expected: JSON.parse(json),
  }));
}

const core = rust(["-p", "merman-render-core", "--all-features", "--lib", "paint_scene::tests::binary_"]);
const fixtures = samples(core);
const families = samples(rust(["-p", "merman", "--features", "all-diagrams,layout-shoal,draw-list",
  "--test", "integration", "draw_list::binary_family_roundtrips"]));
assert.equal(fixtures.length, 2);
assert.equal(families.length, 24);
const { bytes, expected } = fixtures[0];
const start = (s: number) => bytes.readUInt32LE(36 + 16 * s);
const size = (s: number) => bytes.readUInt32LE(40 + 16 * s);
const count = (s: number) => bytes.readUInt32LE(44 + 16 * s);
const at = (s: number, i = 0) => start(s) + 4 * (count(s) + 1) + bytes.readUInt32LE(start(s) + i * 4);

test("Rust goldens preserve every JSON v1 field, omission and signed zero", () => {
  for (const { bytes, expected } of [...fixtures, ...families]) {
    assert.deepStrictEqual(openDrawList(bytes).toObject(), expected, expected.family);
  }
  assert.equal(expected.edgeLayers.clips[0], null);
  assert.deepEqual(expected.edgeLayers.paths[1], []);
  assert.equal(expected.markers.length, 4);
  assert.equal(count(7), 3);
  assert.deepEqual(fixtures[1].expected.markers, []);
});

test("streaming groups keep path commands in the original byte view", () => {
  for (const { bytes, expected } of [...fixtures, ...families]) {
    const view = openDrawList(bytes);
    const drawing = view.readDrawing();
    assert.equal(drawing.groupCount, expected.groups.length);
    assert.equal(drawing.markerCount, expected.markers.length);
    assert.deepEqual(drawing.edgeLayers, expected.edgeLayers);
    let itemIndex = 0;
    let groupIndex = 0;
    for (const group of drawing.groups) {
      const reference = expected.groups[groupIndex++];
      assert.equal(group.items.length, reference.items.length);
      for (const item of group.items) {
        const path = "path" in item ? item.path : item;
        if (path && "commands" in path) {
          assert.equal(path.commands.view, view);
          assert.equal(path.commands.item, itemIndex);
        }
        itemIndex++;
      }
    }
    assert.equal(groupIndex, drawing.groupCount);
    assert.throws(() => view.readDrawing({ maxMaterializedBytes: 0 }), /materialization budget/);
  }
});

test("streaming a large path charges the view but not per-command objects", () => {
  // Extend the final path in the Rust fixture with lineTo commands. All later
  // sections retain their alignment, and all existing indices stay unchanged.
  const extra = 270_000;
  const commandBytes = extra * 8, geometryBytes = extra * 16;
  const commandEnd = start(11), geometryEnd = start(12);
  const large = Buffer.concat([
    bytes.subarray(0, commandEnd), Buffer.alloc(commandBytes),
    bytes.subarray(commandEnd, geometryEnd), Buffer.alloc(geometryBytes),
    bytes.subarray(geometryEnd),
  ]);
  large.writeUInt32LE(large.length, 16);
  for (const [section, added] of [[10, commandBytes], [11, geometryBytes]]) {
    large.writeUInt32LE(size(section) + added, 40 + section * 16);
    large.writeUInt32LE(count(section) + added / 8, 44 + section * 16);
  }
  large.writeUInt32LE(commandEnd + commandBytes, 36 + 11 * 16);
  for (const section of [12, 13]) {
    large.writeUInt32LE(start(section) + commandBytes + geometryBytes, 36 + section * 16);
  }
  let last = count(9) - 1;
  while (last >= 0 && ![4, 5].includes(bytes.readUInt32LE(at(9, last)))) last--;
  assert.ok(last >= 0);
  const length = at(9, last) + 12;
  large.writeUInt32LE(bytes.readUInt32LE(length) + extra, length);
  for (let i = 0; i < extra; i++) {
    large.writeUInt32LE(1, commandEnd + i * 8);
    large.writeUInt32LE(count(11) + i * 2, commandEnd + i * 8 + 4);
    large.writeDoubleLE(i, geometryEnd + commandBytes + i * 16);
  }
  const view = openDrawList(large);
  assert.throws(() => view.toObject(), /materialization budget/);
  let visited = 0;
  for (const group of view.readDrawing().groups) {
    for (const item of group.items) {
      const path = item.kind === "windowedPath" ? item.path : item.kind === "path" ? item : null;
      if (path?.commands.item === last) {
        path.commands.view.forEachPathCommand(last, () => visited++);
      }
    }
  }
  assert.equal(visited, bytes.readUInt32LE(length) + extra);
});

test("shared markers and windows remain traversable above the materialization budget", () => {
  const amplified = Array.from(core.matchAll(/AMPLIFIED (markers|windows) ([0-9a-f]+)/g));
  assert.equal(amplified.length, 2);
  for (const [, name, hex] of amplified) {
    const bytes = Buffer.from(hex, "hex");
    assert.ok(bytes.length < 80 * 1024);
    const view = openDrawList(bytes);
    assert.throws(() => view.toObject(), /materialization budget/);
    if (name === "markers") {
      assert.equal(view.readDrawing().markerCount, 512);
    } else {
      assert.throws(() => view.readDrawing(), /materialization budget/);
    }
    let paths = 0, commands = 0;
    view.forEachGroup(group => view.forEachItem(group, item => {
      paths++;
      view.forEachPathCommand(item, () => commands++);
    }));
    assert.equal(paths, name === "markers" ? 1 : 512);
    assert.equal(commands, paths * 2);
    const drawing = view.toObject({ maxMaterializedBytes: 80 * 1024 * 1024 });
    if (name === "markers") {
      assert.equal(drawing.markers.length, 512);
      assert.equal(drawing.markers[511].extraParts?.[0].commands.length, 512);
    } else {
      const last = drawing.groups[0].items[511];
      assert.ok("window" in last && last.window?.cutouts.length === 704);
    }
  }
});

test("materialization limits are per call and reject invalid overrides", () => {
  const view = openDrawList(bytes);
  for (const limit of [-1, 0, 1.5, NaN, Infinity, Number.MAX_SAFE_INTEGER + 1]) {
    assert.throws(() => view.toObject({ maxMaterializedBytes: limit }), RangeError);
  }
  assert.deepStrictEqual(view.toObject(), expected);
});

test("cutouts collapsed by Rust coordinate snapping are omitted before encoding", () => {
  const sample = /SNAPPED ([0-9a-f]+) ([^\r\n]+)/.exec(core);
  assert.ok(sample);
  const view = openDrawList(Buffer.from(sample[1], "hex"));
  const drawing = JSON.parse(sample[2]);
  assert.deepStrictEqual(view.toObject(), drawing);
  assert.deepStrictEqual(drawing.groups[0].items[0].window.cutouts, [{ min: [0, 0], max: [1e-6, 1] }]);
});

test("unaligned Uint8Array and Node Buffer slices share exactly the original bytes", () => {
  for (const offset of [1, 3, 7, 16]) {
    for (const storage of [new Uint8Array(bytes.length + 32), Buffer.alloc(bytes.length + 32)]) {
      storage.fill(0xff);
      storage.set(bytes, offset);
      const slice = storage.subarray(offset, offset + bytes.length);
      const view = openDrawList(slice);
      assert.equal(view.data.buffer, storage.buffer);
      assert.equal(view.data.byteOffset, slice.byteOffset);
      assert.equal(view.data.byteLength, bytes.length);
      assert.deepStrictEqual(view.toObject(), expected);
      assert.throws(() => openDrawList(slice.subarray(0, -1)));
    }
  }
});

test("numeric visitors replay all item tags, command arguments, arc flags and run positions", () => {
  const view = openDrawList(bytes);
  const tags = new Set<number>(), ops = new Set<number>();
  let groups = 0, items = 0;
  view.forEachGroup((group, _role, id) => {
    const source = expected.groups[group];
    assert.equal(group, groups++);
    assert.equal(id === 0xffffffff ? null : view.string(id), source.id);
    let local = 0;
    view.forEachItem(group, (item, kind, _style, offset) => {
      assert.equal(item, items++);
      tags.add(kind);
      assert.equal(view.data.getUint32(offset, true), kind);
      const model = source.items[local++];
      const commands = (model.path ?? model).commands ?? [];
      let visited = 0;
      view.forEachPathCommand(item, (op, flags, position, arity) => {
        ops.add(op);
        const command = commands[visited++];
        const values = Array.from({ length: arity }, (_, i) => view.data.getFloat64(position + 8 * i, true));
        assert.deepEqual(values, [command.control, command.control1, command.control2,
          command.radii, command.xAxisRotationDeg, command.end].filter(v => v !== undefined).flat());
        assert.equal(flags, (command.largeArc ? 1 : 0) | (command.clockwise ? 2 : 0));
      });
      assert.equal(visited, commands.length);
      const runs = model.runs ?? (model.kind === "text" ? [model] : []);
      let run = 0;
      view.forEachTextRun(item, (id, x, y, dy) => {
        const r = runs[run++];
        assert.equal(view.string(id), r.text);
        assert.equal(view.string(id), r.text);
        assert.deepEqual([x, y, dy], [...r.position, r.dy]);
      });
      assert.equal(run, runs.length);
    });
    assert.equal(local, source.items.length);
  });
  assert.equal(groups, expected.groups.length);
  assert.equal(tags.size, 8);
  assert.equal(ops.size, 6);
  assert.throws(() => view.string(count(1)));
  assert.throws(() => view.forEachItem(-1, () => {}));
  assert.throws(() => view.forEachTextRun(items, () => {}));
});

test("every truncation and every high-bit mutation agrees with Rust", () => {
  const mask = /MUTATIONS ([01]+)/.exec(core)?.[1];
  assert.equal(mask?.length, bytes.length);
  const corrupted = Buffer.from(bytes);
  for (let i = 0; i < bytes.length; i++) {
    assert.throws(() => openDrawList(bytes.subarray(0, i)), RangeError);
    corrupted[i] ^= 0x80;
    let valid = true;
    try { openDrawList(corrupted); } catch (err) {
      assert.ok(err instanceof RangeError);
      valid = false;
    }
    assert.equal(valid, mask![i] === "1", "mutation at " + i);
    corrupted[i] ^= 0x80;
  }
});

function reject(offset: number, value: number, width = 4) {
  const copy = Buffer.from(bytes);
  if (width === 8) copy.writeDoubleLE(value, offset);
  else copy.writeUIntLE(value, offset, width);
  assert.ok(!copy.equals(bytes));
  assert.throws(() => openDrawList(copy), RangeError, "offset " + offset);
}

test("header, directory, overlaps, overflow, offsets, alignment and zero padding", () => {
  for (const offset of [0, 4, 6, 8, 12, 16, 20, 24, 28]) reject(offset, 0xffffffff);
  for (let i = 0; i < 14; i++) {
    const entry = 32 + i * 16;
    reject(entry + 2, 1, 2);
    reject(entry + 4, start(i) + 1);
    reject(entry + 4, bytes.length + 8);
    reject(entry + 8, 0xffffffff);
    reject(entry + 12, 0xffffffff);
    if (size(i) % 8) reject(start(i) + size(i), 1, 1);
  }
  reject(52, start(0));
  reject(start(1), 1);
  reject(start(1) + 8, 0);
  reject(start(9) + 4, 0xffffffff);
});

test("invalid UTF-8, nonfinite floats, opcodes, arity, flags, semantic ranges and references", () => {
  for (const seq of [[0xff], [0x80], [0xc0, 0xaf], [0xe0, 0x80, 0x80], [0xed, 0xa0, 0x80],
    [0xf0, 0x80, 0x80, 0x80], [0xf4, 0x90, 0x80, 0x80], [0xf5, 0x80, 0x80, 0x80]]) {
    const copy = Buffer.from(bytes);
    copy.set(seq, at(1));
    assert.throws(() => openDrawList(copy), RangeError);
  }
  reject(at(1, 1) - 1, 0xc2, 1);
  for (const offset of [start(0) + 16, start(2), start(11), start(12) + 4, at(4) + 16]) {
    for (const value of [NaN, Infinity, -Infinity]) reject(offset, value, 8);
  }
  reject(start(2), 256, 8);
  reject(start(0) + 48, 0, 8);
  reject(start(0) + 48, 1e-7, 8);
  const smallest = Buffer.from(bytes);
  smallest.writeDoubleLE(1e-6, start(0) + 48);
  assert.equal(openDrawList(smallest).toObject().viewport.width, 1e-6);
  reject(start(10), 6);
  reject(start(10), 2);
  reject(start(10) + 1, 1, 1);
  reject(start(10) + 2, 1, 1);
  reject(start(10) + 9, 4, 1);
  reject(start(10) + 12, 1);
  reject(start(3) + 12, 1);
  reject(start(0), count(1));
  reject(start(0) + 68, count(7));
  reject(at(4), count(2));
  reject(at(4) + 4, 1001);
  reject(start(8) + 8, count(5));
  reject(start(8) + 24, count(9));
  reject(at(9), 8);
  reject(at(9) + 4, count(3));
  reject(at(9) + 16, expected.markers.length);
  reject(at(9) + 24, count(6));
  reject(at(13, 1), 0);
  reject(at(13, 1) + 8, expected.markers.length);
});
