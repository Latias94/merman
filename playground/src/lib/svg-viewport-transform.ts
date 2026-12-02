export interface Point {
  readonly x: number;
  readonly y: number;
}

export function wheelDeltaPixels(mode: number, delta: number, viewportHeight: number): number {
  if (mode === 1) return delta * 16;
  if (mode === 2) return delta * viewportHeight;
  return delta;
}

/** Keep the diagram point under the starting pointer under its new position after zooming. */
export function positionAfterZoom(
  position: Point,
  startOffset: Point,
  nextOffset: Point,
  zoomRatio: number,
): Point {
  return {
    x: nextOffset.x - (startOffset.x - position.x) * zoomRatio,
    y: nextOffset.y - (startOffset.y - position.y) * zoomRatio,
  };
}
