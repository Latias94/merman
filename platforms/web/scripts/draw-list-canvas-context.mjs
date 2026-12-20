export function createMockCanvasContext() {
  const ops = [];
  const state = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineCap: "butt",
    lineJoin: "miter",
    font: "",
    textAlign: "start",
    textBaseline: "alphabetic",
    globalAlpha: 1,
    lineDash: [],
  };
  const stack = [];
  const canvas = { width: 0, height: 0, style: {} };

  const ctx = {
    canvas,
    get fillStyle() { return state.fillStyle; },
    set fillStyle(v) { state.fillStyle = v; },
    get strokeStyle() { return state.strokeStyle; },
    set strokeStyle(v) { state.strokeStyle = v; },
    get lineWidth() { return state.lineWidth; },
    set lineWidth(v) { state.lineWidth = v; },
    get lineCap() { return state.lineCap; },
    set lineCap(v) { state.lineCap = v; },
    get lineJoin() { return state.lineJoin; },
    set lineJoin(v) { state.lineJoin = v; },
    get font() { return state.font; },
    set font(v) { state.font = v; },
    get textAlign() { return state.textAlign; },
    set textAlign(v) { state.textAlign = v; },
    get textBaseline() { return state.textBaseline; },
    set textBaseline(v) { state.textBaseline = v; },
    get globalAlpha() { return state.globalAlpha; },
    set globalAlpha(v) { state.globalAlpha = v; },
    save() {
      stack.push({ ...state });
      ops.push(["save"]);
    },
    restore() {
      Object.assign(state, stack.pop() ?? {});
      ops.push(["restore"]);
    },
    setTransform(...args) { ops.push(["setTransform", ...args]); },
    transform(...args) { ops.push(["transform", ...args]); },
    clearRect(...args) { ops.push(["clearRect", ...args]); },
    fillRect(...args) { ops.push(["fillRect", state.fillStyle, ...args]); },
    beginPath() { ops.push(["beginPath"]); },
    closePath() { ops.push(["closePath"]); },
    moveTo(...args) { ops.push(["moveTo", ...args]); },
    lineTo(...args) { ops.push(["lineTo", ...args]); },
    quadraticCurveTo(...args) { ops.push(["quadraticCurveTo", ...args]); },
    bezierCurveTo(...args) { ops.push(["bezierCurveTo", ...args]); },
    rect(...args) { ops.push(["rect", ...args]); },
    arc(...args) { ops.push(["arc", ...args]); },
    ellipse(...args) { ops.push(["ellipse", ...args]); },
    clip(rule) { ops.push(["clip", rule ?? "nonzero"]); },
    setLineDash(dash) { state.lineDash = [...dash]; ops.push(["setLineDash", [...dash]]); },
    fill() { ops.push(["fill", state.fillStyle, state.globalAlpha]); },
    stroke() {
      ops.push(["stroke", state.strokeStyle, state.lineWidth, state.lineCap, state.lineJoin, [...state.lineDash]]);
    },
    fillText(text, x, y, maxWidth) {
      ops.push(["fillText", text, x, y, maxWidth ?? null, state.font, state.textAlign, state.textBaseline]);
    },
    drawImage(source, dx, dy) {
      ops.push(["drawImage", source, dx, dy, state.globalAlpha]);
    },
    measureText(text) {
      return {
        width: text.length * 8,
        actualBoundingBoxAscent: 11,
        actualBoundingBoxDescent: 3,
      };
    },
  };

  return { ctx, ops, canvas };
}
