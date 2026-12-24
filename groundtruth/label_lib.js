// Pure logic for label.html: no DOM, so it can be tested with `node --test`.
// In the browser it is exposed as `LabelLib`.
(function () {
  const STATUSES = ['visible', 'occluded', 'blurred'];

  // Parse a ground-truth CSV (video,frame_index,x_px,y_px,status,target) into
  // { frame: {x, y, status:'visible'} | {status} }. Rows that are malformed or
  // name a frame outside `frames` are skipped, never thrown on.
  function parseLabelCsv(text, frames) {
    const known = new Set(frames);
    const out = {};
    for (const line of text.split(/\r?\n/).slice(1)) {
      if (!line.trim()) continue;
      const [, frameStr, xStr, yStr, status] = line.split(',');
      const frame = Number(frameStr);
      if (!known.has(frame) || !STATUSES.includes(status)) continue;
      if (status !== 'visible') { out[frame] = { status }; continue; }
      const x = Number(xStr), y = Number(yStr);
      if (xStr === '' || yStr === '' || !Number.isFinite(x) || !Number.isFinite(y)) continue;
      out[frame] = { x, y, status };
    }
    return out;
  }

  // Frames of `frames` not yet in `opened`, in `frames` order.
  function unopenedFrames(frames, opened) {
    const seen = new Set(opened);
    return frames.filter(f => !seen.has(f));
  }

  // Distance in pixels between two points, to one decimal.
  function plateDistance(a, b) {
    return Math.round(Math.hypot(a.x - b.x, a.y - b.y) * 10) / 10;
  }

  const api = { parseLabelCsv, unopenedFrames, plateDistance };
  if (typeof module !== 'undefined') module.exports = api;
  else globalThis.LabelLib = api;
})();
