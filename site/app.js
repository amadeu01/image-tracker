// Interactive VBT Review & Live Simulator + CLI Tab Switcher for image-tracker GitHub Pages

const REPS = [
  {
    rep: 1,
    startFrame: 310,
    bottomFrame: 362,
    endFrame: 410,
    depthM: 0.64,
    peakVel: 0.96,
    meanVel: 0.72,
    durationS: 1.67,
    descentPts: [[148, 76], [145, 130], [142, 195], [144, 255], [147, 286]],
    ascentPts:  [[147, 286], [152, 244], [155, 182], [153, 122], [149, 77]],
  },
  {
    rep: 2,
    startFrame: 455,
    bottomFrame: 509,
    endFrame: 560,
    depthM: 0.65,
    peakVel: 0.93,
    meanVel: 0.69,
    durationS: 1.75,
    descentPts: [[149, 77], [146, 134], [143, 200], [145, 260], [148, 290]],
    ascentPts:  [[148, 290], [154, 247], [157, 186], [154, 125], [150, 78]],
  },
  {
    rep: 3,
    startFrame: 608,
    bottomFrame: 664,
    endFrame: 720,
    depthM: 0.63,
    peakVel: 0.89,
    meanVel: 0.65,
    durationS: 1.87,
    descentPts: [[150, 78], [147, 136], [144, 198], [146, 254], [149, 283]],
    ascentPts:  [[149, 283], [156, 238], [159, 179], [156, 121], [151, 79]],
  },
  {
    rep: 4,
    startFrame: 772,
    bottomFrame: 830,
    endFrame: 893,
    depthM: 0.64,
    peakVel: 0.85,
    meanVel: 0.61,
    durationS: 2.02,
    descentPts: [[151, 79], [147, 138], [143, 204], [145, 259], [149, 287]],
    ascentPts:  [[149, 287], [158, 241], [162, 182], [157, 124], [151, 80]],
  },
  {
    rep: 5,
    startFrame: 948,
    bottomFrame: 1009,
    endFrame: 1080,
    depthM: 0.62,
    peakVel: 0.80,
    meanVel: 0.56,
    durationS: 2.20,
    descentPts: [[151, 80], [146, 139], [141, 201], [144, 255], [148, 280]],
    ascentPts:  [[148, 280], [160, 235], [165, 178], [159, 122], [152, 81]],
  },
  {
    rep: 6,
    startFrame: 1140,
    bottomFrame: 1206,
    endFrame: 1288,
    depthM: 0.61,
    peakVel: 0.74,
    meanVel: 0.51,
    durationS: 2.47,
    descentPts: [[152, 81], [145, 140], [140, 202], [143, 253], [148, 277]],
    ascentPts:  [[148, 277], [163, 232], [168, 174], [161, 120], [153, 82]],
  },
];

const TOTAL_FRAMES = 1420;
const FPS = 60;

const state = {
  selectedRepIdx: 2,
  showFullPath: false,
  mode: 'results',
  stopThresholdPct: 20,
  playing: !window.matchMedia('(prefers-reduced-motion: reduce)').matches,
  animT: 0.68,
};

function velocityLossPct(rep) {
  const base = REPS[0].meanVel;
  return Math.max(0, ((base - rep.meanVel) / base) * 100);
}

function severityForLoss(lossPct, threshold) {
  if (lossPct >= threshold) return 'red';
  if (lossPct >= threshold * 0.5) return 'amber';
  return 'green';
}

function colorForSeverity(sev) {
  if (sev === 'red') return '#e05a5a';
  if (sev === 'amber') return '#d9a53f';
  return '#3fbf77';
}

function interpolatePolyline(pts, t) {
  if (pts.length === 0) return [150, 150];
  if (pts.length === 1) return pts[0];
  const scaled = Math.max(0, Math.min(1, t)) * (pts.length - 1);
  const idx = Math.min(pts.length - 2, Math.floor(scaled));
  const frac = scaled - idx;
  return [
    pts[idx][0] + (pts[idx + 1][0] - pts[idx][0]) * frac,
    pts[idx][1] + (pts[idx + 1][1] - pts[idx][1]) * frac,
  ];
}

function repPoints(rep) {
  return [...rep.descentPts, ...rep.ascentPts.slice(1)];
}

function selectRep(idx) {
  if (Number.isNaN(idx) || idx < 0 || idx >= REPS.length) return;
  state.selectedRepIdx = idx;
  state.animT = 0;
  renderDiscreteState();
  renderPlayheadFrame();
}

// Updates only discrete UI structures (tables, chart, scrub segments, tabs,
// banners). Never called from the 60 fps animation loop, so DOM nodes stay
// stable across mousedown -> mouseup and hover tooltips never flicker.
function renderDiscreteState() {
  const activeRep = REPS[state.selectedRepIdx];
  const pts = repPoints(activeRep);

  const fullPathBtn = document.getElementById('btn-full-path');
  if (fullPathBtn) {
    fullPathBtn.classList.toggle('active', state.showFullPath);
    fullPathBtn.setAttribute('aria-pressed', String(state.showFullPath));
    fullPathBtn.textContent = state.showFullPath ? 'Full Path: ON' : 'Full Path: OFF (Per-Rep)';
  }

  const playBtn = document.getElementById('btn-play-toggle');
  if (playBtn) {
    playBtn.textContent = state.playing ? '⏸ Pause' : '▶ Loop Rep';
  }

  const resultsBtn = document.getElementById('mode-btn-results');
  const liveBtn = document.getElementById('mode-btn-live');
  if (resultsBtn && liveBtn) {
    const isResults = state.mode === 'results';
    resultsBtn.classList.toggle('active', isResults);
    resultsBtn.setAttribute('aria-selected', String(isResults));
    liveBtn.classList.toggle('active', !isResults);
    liveBtn.setAttribute('aria-selected', String(!isResults));
  }

  const hintLeft = document.getElementById('sim-hint-left');
  if (hintLeft) {
    hintLeft.textContent = state.mode === 'results'
      ? `Reviewing Rep #${activeRep.rep} (${activeRep.meanVel.toFixed(2)} m/s mean concentric · −${velocityLossPct(activeRep).toFixed(1)}% loss vs Rep 1)`
      : `Live HUD design preview (PLAN 13.6) · ZNCC anchor score 0.94 · 0 gaps · motion gate active`;
  }

  const bgPathsGroup = document.getElementById('svg-bg-paths');
  if (bgPathsGroup) {
    bgPathsGroup.innerHTML = state.showFullPath
      ? REPS.map((r, idx) => {
          if (idx === state.selectedRepIdx) return '';
          const poly = repPoints(r).map((p) => p.join(',')).join(' ');
          return `<polyline points="${poly}" fill="none" stroke="#4ade80" stroke-width="1.6" stroke-opacity="0.28" stroke-linejoin="round"/>`;
        }).join('')
      : '';
  }

  const activePathEl = document.getElementById('svg-active-path');
  if (activePathEl) {
    activePathEl.setAttribute('points', pts.map((p) => p.join(',')).join(' '));
  }

  const bottomTickEl = document.getElementById('svg-bottom-tick');
  if (bottomTickEl) {
    const b = activeRep.descentPts[activeRep.descentPts.length - 1];
    bottomTickEl.setAttribute('x1', String(b[0] - 10));
    bottomTickEl.setAttribute('x2', String(b[0] + 10));
    bottomTickEl.setAttribute('y1', String(b[1]));
    bottomTickEl.setAttribute('y2', String(b[1]));
  }

  const clipHud = document.getElementById('sim-clip-hud');
  if (clipHud) {
    clipHud.textContent = `Rep #${activeRep.rep} · frames ${activeRep.startFrame}–${activeRep.endFrame}`;
  }

  const scrubContainer = document.getElementById('sim-scrub-segments');
  if (scrubContainer) {
    scrubContainer.innerHTML = REPS.map((r, idx) => {
      const leftPct = (r.startFrame / TOTAL_FRAMES) * 100;
      const widthPct = ((r.endFrame - r.startFrame) / TOTAL_FRAMES) * 100;
      const loss = velocityLossPct(r);
      const sev = severityForLoss(loss, state.stopThresholdPct);
      const col = colorForSeverity(sev);
      const selectedClass = idx === state.selectedRepIdx ? 'selected' : '';
      return `<div class="scrub-rep-seg ${selectedClass}" data-rep-idx="${idx}" title="Rep #${r.rep}: ${r.meanVel.toFixed(2)} m/s (−${loss.toFixed(1)}%)" style="left:${leftPct.toFixed(2)}%;width:${widthPct.toFixed(2)}%;background:${col}33;border:1px solid ${col};"></div>`;
    }).join('');
  }

  const resultsPane = document.getElementById('sim-results-pane');
  const livePane = document.getElementById('sim-live-pane');
  if (resultsPane && livePane) {
    resultsPane.style.display = state.mode === 'results' ? 'flex' : 'none';
    livePane.style.display = state.mode === 'live' ? 'flex' : 'none';
  }

  const maxLoss = Math.max(...REPS.map(velocityLossPct));
  const crossedIdx = REPS.findIndex((r) => velocityLossPct(r) >= state.stopThresholdPct);

  const maxLossEl = document.getElementById('hm-max-loss');
  if (maxLossEl) {
    maxLossEl.textContent = `−${maxLoss.toFixed(1)}%`;
    maxLossEl.style.color = colorForSeverity(severityForLoss(maxLoss, state.stopThresholdPct));
  }

  const stopBanner = document.getElementById('sim-stop-banner');
  if (stopBanner) {
    if (crossedIdx !== -1) {
      stopBanner.className = 'stop-banner';
      stopBanner.innerHTML = `<span>Coaching cue: crossed <strong>${state.stopThresholdPct}%</strong> VL target on <strong>Rep #${REPS[crossedIdx].rep}</strong></span><span style="font-family:var(--font-mono);font-size:11px;">theory.md §9.3</span>`;
    } else {
      stopBanner.className = 'stop-banner ok';
      stopBanner.innerHTML = `<span>All 6 reps stayed within the <strong>${state.stopThresholdPct}%</strong> velocity-loss ceiling</span><span style="font-family:var(--font-mono);font-size:11px;">max −${maxLoss.toFixed(1)}%</span>`;
    }
  }

  renderVelocityChart();

  const tbody = document.getElementById('sim-rep-tbody');
  if (tbody) {
    tbody.innerHTML = REPS.map((r, idx) => {
      const loss = velocityLossPct(r);
      const sev = severityForLoss(loss, state.stopThresholdPct);
      const pillClass = sev === 'red' ? 'loss-red' : sev === 'amber' ? 'loss-amber' : 'loss-green';
      const selClass = idx === state.selectedRepIdx ? 'selected' : '';
      return `<tr class="rep-row ${selClass}" data-rep-idx="${idx}">
        <td style="border-left:3px solid ${colorForSeverity(sev)};font-weight:600;">#${r.rep}</td>
        <td>${r.depthM.toFixed(2)} m</td>
        <td>${r.meanVel.toFixed(2)} m/s</td>
        <td>${r.peakVel.toFixed(2)} m/s</td>
        <td><span class="loss-pill ${pillClass}">${idx === 0 ? 'baseline' : '−' + loss.toFixed(1) + '%'}</span></td>
      </tr>`;
    }).join('');
  }

  const liveLossVal = document.getElementById('live-loss-val');
  const liveLossFill = document.getElementById('live-loss-fill');
  const curLoss = velocityLossPct(activeRep);
  if (liveLossVal) {
    liveLossVal.textContent = `−${curLoss.toFixed(1)}%`;
    liveLossVal.style.color = colorForSeverity(severityForLoss(curLoss, state.stopThresholdPct));
  }
  if (liveLossFill) {
    const pctWidth = Math.min(100, (curLoss / 35) * 100);
    liveLossFill.style.width = `${pctWidth.toFixed(1)}%`;
  }
  const liveRepNum = document.getElementById('live-rep-num');
  if (liveRepNum) liveRepNum.textContent = String(activeRep.rep);
}

// Lightweight per-animation-frame update: mutates only attributes/text of
// persistent elements without detaching any clickable DOM nodes.
function renderPlayheadFrame() {
  const activeRep = REPS[state.selectedRepIdx];
  const pts = repPoints(activeRep);
  const clampedT = ((state.animT % 1) + 1) % 1;
  const pos = interpolatePolyline(pts, clampedT);
  const isConcentric = clampedT >= 0.5;
  const currentFrame = Math.round(
    activeRep.startFrame + (activeRep.endFrame - activeRep.startFrame) * clampedT
  );
  const currentSec = (currentFrame / FPS).toFixed(2);

  const phaseProgress = isConcentric ? (clampedT - 0.5) * 2 : clampedT * 2;
  const instSpeed = Math.max(0, Math.sin(phaseProgress * Math.PI) * activeRep.peakVel).toFixed(2);

  const markerOuter = document.getElementById('svg-marker-outer');
  const markerInner = document.getElementById('svg-marker-inner');
  const plateGroup = document.getElementById('svg-plate-group');
  if (markerOuter && markerInner) {
    markerOuter.setAttribute('cx', pos[0].toFixed(1));
    markerOuter.setAttribute('cy', pos[1].toFixed(1));
    markerInner.setAttribute('cx', pos[0].toFixed(1));
    markerInner.setAttribute('cy', pos[1].toFixed(1));
  }
  if (plateGroup) {
    plateGroup.setAttribute('transform', `translate(${pos[0].toFixed(1)}, ${pos[1].toFixed(1)})`);
  }

  const velHud = document.getElementById('sim-vel-hud');
  if (velHud) {
    velHud.innerHTML = `${instSpeed} <span style="font-size:11px;color:#a0a0aa;">m/s</span>`;
    velHud.style.color = isConcentric ? '#4ade80' : '#6ea3ec';
  }
  const phaseHud = document.getElementById('sim-phase-hud');
  if (phaseHud) {
    phaseHud.textContent = isConcentric ? 'CONCENTRIC ▲' : 'ECCENTRIC ▼';
  }

  const frameReadout = document.getElementById('sim-frame-readout');
  if (frameReadout) {
    frameReadout.innerHTML = `frame <strong style="color:#ececef">${currentFrame}</strong> / ${TOTAL_FRAMES} · ${currentSec}s`;
  }

  const playhead = document.getElementById('sim-playhead');
  if (playhead) {
    playhead.style.left = `${((currentFrame / TOTAL_FRAMES) * 100).toFixed(2)}%`;
  }

  const livePhaseLabel = document.getElementById('live-phase-label');
  if (livePhaseLabel) {
    livePhaseLabel.textContent = isConcentric ? 'Concentric ▲' : 'Eccentric ▼';
    livePhaseLabel.style.color = isConcentric ? '#4ade80' : '#6ea3ec';
  }
}

function renderVelocityChart() {
  const svg = document.getElementById('sim-vel-chart');
  if (!svg) return;
  const W = 390;
  const H = 132;
  const padL = 38;
  const padR = 16;
  const padT = 14;
  const padB = 22;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const yMin = 0.40;
  const yMax = 0.80;
  const xFor = (i) => padL + (i / (REPS.length - 1)) * plotW;
  const yFor = (v) => padT + ((yMax - v) / (yMax - yMin)) * plotH;

  const baseVel = REPS[0].meanVel;
  const threshVel = baseVel * (1 - state.stopThresholdPct / 100);
  const threshY = yFor(threshVel);

  let html = '';
  [0.8, 0.7, 0.6, 0.5, 0.4].forEach((tick) => {
    const y = yFor(tick);
    html += `<line x1="${padL}" y1="${y}" x2="${W - padR}" y2="${y}" stroke="#2a2a30" stroke-width="1"/>`;
    html += `<text x="${padL - 6}" y="${y + 3.5}" text-anchor="end" fill="#6e6e78" font-family="IBM Plex Mono, monospace" font-size="9.5">${tick.toFixed(1)}</text>`;
  });

  if (threshVel >= yMin && threshVel <= yMax) {
    html += `<line x1="${padL}" y1="${threshY}" x2="${W - padR}" y2="${threshY}" stroke="#e05a5a" stroke-width="1.2" stroke-dasharray="4 3"/>`;
    html += `<text x="${W - padR - 2}" y="${threshY - 4}" text-anchor="end" fill="#f28080" font-family="IBM Plex Mono, monospace" font-size="9">−${state.stopThresholdPct}% stop</text>`;
  }

  const linePts = REPS.map((r, i) => `${xFor(i).toFixed(1)},${yFor(r.meanVel).toFixed(1)}`).join(' ');
  html += `<polyline points="${linePts}" fill="none" stroke="#6ea3ec" stroke-width="2"/>`;

  REPS.forEach((r, i) => {
    const cx = xFor(i);
    const cy = yFor(r.meanVel);
    const loss = velocityLossPct(r);
    const col = colorForSeverity(severityForLoss(loss, state.stopThresholdPct));
    const isSel = i === state.selectedRepIdx;
    const rad = isSel ? 6.5 : 4.5;
    if (isSel) {
      html += `<circle cx="${cx}" cy="${cy}" r="10" fill="${col}" fill-opacity="0.22"/>`;
    }
    html += `<circle class="chart-rep-dot" data-rep-idx="${i}" cx="${cx}" cy="${cy}" r="${rad}" fill="${col}" stroke="#141416" stroke-width="1.5" style="cursor:pointer"/>`;
    html += `<text x="${cx}" y="${H - 5}" text-anchor="middle" fill="${isSel ? '#ececef' : '#6e6e78'}" font-family="IBM Plex Mono, monospace" font-size="9.5">#${r.rep}</text>`;
  });

  svg.innerHTML = html;
}

function attachDelegatedRepClick(containerId, itemSelector) {
  const container = document.getElementById(containerId);
  container?.addEventListener('click', (e) => {
    const target = e.target.closest?.(itemSelector);
    if (!target) return;
    selectRep(Number(target.getAttribute('data-rep-idx')));
  });
}

function initSimulator() {
  attachDelegatedRepClick('sim-scrub-segments', '[data-rep-idx]');
  attachDelegatedRepClick('sim-vel-chart', '[data-rep-idx]');
  attachDelegatedRepClick('sim-rep-tbody', '[data-rep-idx]');

  document.getElementById('btn-full-path')?.addEventListener('click', () => {
    state.showFullPath = !state.showFullPath;
    renderDiscreteState();
  });

  document.getElementById('btn-play-toggle')?.addEventListener('click', () => {
    state.playing = !state.playing;
    renderDiscreteState();
  });

  document.getElementById('btn-prev-rep')?.addEventListener('click', () => {
    selectRep((state.selectedRepIdx - 1 + REPS.length) % REPS.length);
  });

  document.getElementById('btn-next-rep')?.addEventListener('click', () => {
    selectRep((state.selectedRepIdx + 1) % REPS.length);
  });

  document.getElementById('mode-btn-results')?.addEventListener('click', () => {
    state.mode = 'results';
    renderDiscreteState();
  });

  document.getElementById('mode-btn-live')?.addEventListener('click', () => {
    state.mode = 'live';
    renderDiscreteState();
  });

  const slider = document.getElementById('threshold-slider');
  const sliderVal = document.getElementById('threshold-val');
  slider?.addEventListener('input', (e) => {
    state.stopThresholdPct = Number(e.target.value);
    if (sliderVal) sliderVal.textContent = `${state.stopThresholdPct}%`;
    renderDiscreteState();
  });

  renderDiscreteState();
  renderPlayheadFrame();

  let lastTs = performance.now();
  function tick(now) {
    // Clamp dt so resuming a backgrounded browser tab never produces a multi-second jump.
    const dt = Math.min(Math.max(0, (now - lastTs) / 1000), 0.1);
    lastTs = now;
    if (state.playing) {
      const activeRep = REPS[state.selectedRepIdx];
      state.animT = (state.animT + dt / activeRep.durationS) % 1;
      renderPlayheadFrame();
    }
    requestAnimationFrame(tick);
  }
  requestAnimationFrame(tick);
}

function initTabsAndCopy() {
  const tabBtns = document.querySelectorAll('.code-tab-btn');
  const tabPanes = document.querySelectorAll('.code-tab-pane');

  tabBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const target = btn.getAttribute('data-tab');
      tabBtns.forEach((b) => {
        const isActive = b === btn;
        b.classList.toggle('active', isActive);
        b.setAttribute('aria-selected', String(isActive));
      });
      tabPanes.forEach((p) => p.classList.toggle('active', p.id === target));
    });
  });

  document.querySelectorAll('.copy-btn').forEach((btn) => {
    btn.addEventListener('click', async () => {
      const pre = btn.parentElement?.querySelector('pre');
      if (!pre) return;
      try {
        await navigator.clipboard.writeText(pre.innerText.trim());
        const orig = btn.textContent;
        btn.textContent = 'Copied!';
        setTimeout(() => { btn.textContent = orig; }, 1600);
      } catch {
        btn.textContent = 'Press ⌘C';
      }
    });
  });
}

document.addEventListener('DOMContentLoaded', () => {
  initSimulator();
  initTabsAndCopy();
});
