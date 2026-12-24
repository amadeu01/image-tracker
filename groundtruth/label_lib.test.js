// Tests for the pure logic behind label.html. Run: node --test groundtruth/
const test = require('node:test');
const assert = require('node:assert/strict');
const { parseLabelCsv, unopenedFrames, plateDistance } = require('./label_lib.js');

const H = 'video,frame_index,x_px,y_px,status,target\n';

test('parses visible and occluded rows', () => {
  const p = parseLabelCsv(H + 'v5,60,120,300,visible,bar_sleeve_end\nv5,87,,,occluded,bar_sleeve_end\n', [60, 87]);
  assert.deepEqual(p, { 60: { x: 120, y: 300, status: 'visible' }, 87: { status: 'occluded' } });
});
test('header only gives no labels', () => assert.deepEqual(parseLabelCsv(H, [60]), {}));
test('empty text gives no labels', () => assert.deepEqual(parseLabelCsv('', [60]), {}));
test('row for a frame outside the index is ignored', () =>
  assert.deepEqual(parseLabelCsv(H + 'v5,999,1,2,visible,bar_sleeve_end\n', [60]), {}));
test('visible row with a non-numeric coordinate is skipped', () =>
  assert.deepEqual(parseLabelCsv(H + 'v5,60,abc,300,visible,bar_sleeve_end\n', [60]), {}));
test('blank lines and CRLF are tolerated', () =>
  assert.deepEqual(parseLabelCsv(H + '\r\nv5,60,1,2,visible,bar_sleeve_end\r\n\r\n', [60]), { 60: { x: 1, y: 2, status: 'visible' } }));
test('unknown status is skipped', () =>
  assert.deepEqual(parseLabelCsv(H + 'v5,60,1,2,maybe,bar_sleeve_end\n', [60]), {}));
test('unopenedFrames keeps index order', () =>
  assert.deepEqual(unopenedFrames([60, 87, 115], [87]), [60, 115]));
test('unopenedFrames is empty when all opened', () =>
  assert.deepEqual(unopenedFrames([60, 87], [87, 60]), []));
test('plateDistance is euclidean to one decimal', () => {
  assert.equal(plateDistance({ x: 0, y: 0 }, { x: 3, y: 4 }), 5);
  assert.equal(plateDistance({ x: 10, y: 10 }, { x: 11, y: 11 }), 1.4);
});
