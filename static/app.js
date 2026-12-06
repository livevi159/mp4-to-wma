'use strict';

/* ============================================================
   音频转换 MP4 → WMA · 前端
   ============================================================ */

const $ = (s) => document.querySelector(s);
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const esc = (s) => String(s).replace(/[&<>"']/g, (c) =>
  ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

const audio = $('#audio');
const cv = $('#wave');
const ctx = cv.getContext('2d');

const el = {
  list: $('#list'), empty: $('#empty'), count: $('#count'),
  file: $('#file'), add: $('#add'), clear: $('#clear'),
  editor: $('#editor'), edName: $('#edName'), edMeta: $('#edMeta'),
  waveHint: $('#waveHint'),
  play: $('#play'), playSel: $('#playSel'), loop: $('#loop'), curTime: $('#curTime'),
  tStart: $('#tStart'), tEnd: $('#tEnd'), clipInfo: $('#clipInfo'), selAll: $('#selAll'),
  gain: $('#gain'), gainVal: $('#gainVal'), gainMul: $('#gainMul'),
  format: $('#format'), bitrate: $('#bitrate'), outDir: $('#outDir'),
  pickDir: $('#pickDir'), openDir: $('#openDir'),
  go: $('#go'), progWrap: $('#progWrap'), progBar: $('#progBar'), progTxt: $('#progTxt'),
  quit: $('#quit'), toast: $('#toast'),
};

const A = { ctx: null, src: null, gain: null };
let FILES = [];
let activeId = null;
let busy = false;

const activeFile = () => FILES.find((f) => f.id === activeId) || null;

/* ---------------------------------------------------------- 格式化 */
function fmt(t, ms = true) {
  t = Math.max(0, t || 0);
  const m = Math.floor(t / 60);
  const s = t - m * 60;
  return String(m).padStart(2, '0') + ':' +
    (ms ? s.toFixed(3).padStart(6, '0') : String(Math.floor(s)).padStart(2, '0'));
}
function parseTime(str) {
  str = String(str || '').trim().replace(/：/g, ':');
  if (!str) return null;
  if (/^\d+(\.\d+)?$/.test(str)) return parseFloat(str);
  const p = str.split(':').map((x) => parseFloat(x));
  if (p.some((x) => isNaN(x))) return null;
  if (p.length === 2) return p[0] * 60 + p[1];
  if (p.length === 3) return p[0] * 3600 + p[1] * 60 + p[2];
  return null;
}
function gainLinear(db) { return Math.pow(10, db / 20); }

/* ---------------------------------------------------------- toast */
let toastTimer = null;
function toast(msg, isErr) {
  el.toast.textContent = msg;
  el.toast.classList.toggle('err', !!isErr);
  el.toast.classList.remove('hidden');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.toast.classList.add('hidden'), 3200);
}

/* ---------------------------------------------------------- 添加文件 */
async function addFiles(fileList) {
  const arr = Array.from(fileList || []).filter((f) => f.size > 0);
  if (!arr.length) return;

  for (const raw of arr) {
    const item = {
      id: 'tmp_' + Math.random().toString(16).slice(2),
      filename: raw.name,
      duration: 0, size_text: '', track: {}, peaks: [], peakMax: 0.5,
      sel: [0, 0], gain: 0, checked: true,
      status: 'uploading', progress: 0, taskId: null, error: null,
    };
    FILES.push(item);
    render();

    if (!activeId) { activeId = item.id; }

    try {
      // 直接发文件字节, 文件名走请求头 —— 比 multipart 更快, 后端也不用解析
      const r = await fetch('/api/upload', {
        method: 'POST',
        headers: {
          'X-File-Name': encodeURIComponent(raw.name),
          'Content-Type': 'application/octet-stream',
        },
        body: raw,
      });
      const j = await r.json().catch(() => ({ error: '服务无响应' }));
      if (!r.ok) throw new Error(j.error || '上传失败');

      item.id = j.id;
      item.duration = j.duration;
      item.size_text = j.size_text;
      item.track = j.track || {};
      item.peaks = j.peaks || [];
      item.peakMax = item.peaks.reduce((a, b) => (b > a ? b : a), 0.02);
      item.sel = [0, j.duration];
      item.status = 'idle';
      if (activeId && activeId.startsWith('tmp_')) activeId = item.id;
    } catch (e) {
      item.status = 'error';
      item.error = e.message || String(e);
      toast(item.error, true);
    }
    render();
  }

  if (!activeId) {
    const first = FILES.find((f) => f.status === 'idle' || f.status === 'done');
    if (first) activeId = first.id;
    render();
  }
  if (activeFile()) loadAudio(activeFile());
}

/* ---------------------------------------------------------- 渲染 */
function subLine(f) {
  if (f.status === 'uploading') return '正在读取音轨…';
  if (f.status === 'error') return f.error || '处理失败';
  const bits = [];
  const c = (f.track && f.track.codec) ? f.track.codec.toUpperCase() : '';
  if (c) bits.push(c);
  bits.push(f.size_text);
  bits.push('时长 ' + fmt(f.duration, false));
  if (f.duration && (f.sel[0] > 0.01 || f.sel[1] < f.duration - 0.01)) {
    bits.push('剪切 ' + fmt(f.sel[0], false) + ' – ' + fmt(f.sel[1], false));
  }
  if (Math.abs(f.gain) > 0.01) bits.push((f.gain > 0 ? '+' : '') + f.gain.toFixed(1) + ' dB');
  return bits.filter(Boolean).join(' · ');
}

function stateOf(f) {
  if (f.status === 'uploading') return ['读取中', 'run'];
  if (f.status === 'running') return [(f.progress || 0).toFixed(0) + '%', 'run'];
  if (f.status === 'done') return ['已完成', 'ok'];
  if (f.status === 'error') return ['失败', 'err'];
  return ['待转换', ''];
}

function render() {
  el.count.textContent = '共 ' + FILES.length + ' 个文件';
  el.empty.classList.toggle('hidden', FILES.length > 0);

  // 移除旧行, 保留空状态节点
  [...el.list.querySelectorAll('.row')].forEach((n) => n.remove());

  for (const f of FILES) {
    const [txt, cls] = stateOf(f);
    const row = document.createElement('div');
    row.className = 'row' + (f.id === activeId ? ' active' : '') +
      (f.status === 'done' ? ' done' : '') + (f.status === 'error' ? ' error' : '');
    row.dataset.id = f.id;
    row.innerHTML =
      '<input type="checkbox" class="ck"' + (f.checked ? ' checked' : '') + '>' +
      '<div class="ico">' + (f.status === 'done' ? '✓' : '♪') + '</div>' +
      '<div class="rmeta">' +
        '<div class="rname">' + esc(f.filename) + '</div>' +
        '<div class="rsub">' + esc(subLine(f)) + '</div>' +
      '</div>' +
      '<div class="rstate ' + cls + '">' + txt + '</div>' +
      '<div class="rops">' +
        '<button class="txtBtn" data-act="edit">编辑</button>' +
        '<button class="iconBtn del" data-act="del" title="移除">✕</button>' +
      '</div>' +
      (f.status === 'running'
        ? '<div class="miniBar"><i style="width:' + (f.progress || 0) + '%"></i></div>'
        : '');
    el.list.appendChild(row);
  }

  const af = activeFile();
  el.editor.classList.toggle('hidden', !af);
  if (af) {
    el.edName.textContent = af.filename;
    el.edName.title = af.filename;
    const t = af.track || {};
    el.edMeta.textContent =
      (t.codec ? t.codec.toUpperCase() + ' · ' : '') +
      (t.sample_rate ? t.sample_rate + ' Hz · ' : '') +
      (t.channels || '') +
      (af.size_text ? ' · ' + af.size_text : '');
  }
  syncEditor();
  draw();
}

/* ---------------------------------------------------------- 选中 / 音频 */
let hintTimer = null;
function hintOnce() {
  if (hintTimer) return;
  el.waveHint.style.opacity = '1';
  hintTimer = setTimeout(() => { el.waveHint.style.opacity = '0'; }, 5200);
}

function loadAudio(f) {
  if (!f || !f.id || f.status === 'uploading') return;
  audio.pause();
  audio.src = '/api/preview/' + f.id;
  audio.load();
  try { audio.currentTime = f.sel[0] || 0; } catch (_) {}
  hintOnce();
}

function selectFile(id) {
  activeId = id;
  const f = activeFile();
  if (f) loadAudio(f);
  render();
}

/* ---------------------------------------------------------- 波形 */
function draw() {
  const w = cv.clientWidth, h = cv.clientHeight;
  if (!w || !h) return;
  const dpr = window.devicePixelRatio || 1;
  if (cv.width !== Math.round(w * dpr) || cv.height !== Math.round(h * dpr)) {
    cv.width = Math.round(w * dpr);
    cv.height = Math.round(h * dpr);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);

  const padTop = 10, padBot = 16;
  const mid = padTop + (h - padTop - padBot) / 2;
  const amp = (h - padTop - padBot) / 2 - 2;

  ctx.strokeStyle = '#eef1f4';
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.moveTo(0, mid + 0.5);
  ctx.lineTo(w, mid + 0.5);
  ctx.stroke();

  const f = activeFile();
  if (!f || !f.peaks || !f.peaks.length || !f.duration) return;

  const n = f.peaks.length;
  const dispGain = clamp(0.92 / (f.peakMax || 1), 0.92, 8);
  const x0 = Math.max(0, Math.floor((f.sel[0] / f.duration) * w));
  const x1 = Math.min(w, Math.ceil((f.sel[1] / f.duration) * w));

  const lenAt = (x) => {
    const i = clamp(Math.floor((x / w) * n), 0, n - 1);
    return clamp((f.peaks[i] || 0) * dispGain, 0, 1) * amp;
  };
  const envelope = (from, to) => {
    if (to <= from) return;
    ctx.beginPath();
    ctx.moveTo(from, mid);
    for (let x = from; x <= to; x++) ctx.lineTo(x, mid - lenAt(x));
    for (let x = to; x >= from; x--) ctx.lineTo(x, mid + lenAt(x));
    ctx.closePath();
    ctx.fill();
  };

  ctx.fillStyle = '#e4e9ee';
  envelope(0, w);
  ctx.fillStyle = '#31c27c';
  envelope(x0, x1);

  // 时间刻度
  const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800];
  const step = steps.find((s) => f.duration / s <= 9) || 3600;
  ctx.fillStyle = '#b0b6bf';
  ctx.font = '10px ui-monospace, Consolas, monospace';
  ctx.textAlign = 'center';
  for (let t = 0; t <= f.duration + 0.001; t += step) {
    const x = (t / f.duration) * w;
    const label = step >= 60
      ? Math.floor(t / 60) + ':' + String(Math.round(t % 60)).padStart(2, '0')
      : t.toFixed(0) + 's';
    ctx.fillText(label, clamp(x, 12, w - 12), h - 3);
  }

  // 选区边界圆点
  const dot = (x) => {
    ctx.fillStyle = '#fff';
    ctx.strokeStyle = '#31c27c';
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(x + 0.5, padTop);
    ctx.lineTo(x + 0.5, h - padBot);
    ctx.strokeStyle = 'rgba(49,194,124,.45)';
    ctx.lineWidth = 1.5;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(x, padTop, 4.5, 0, Math.PI * 2);
    ctx.fillStyle = '#fff';
    ctx.fill();
    ctx.strokeStyle = '#31c27c';
    ctx.lineWidth = 2;
    ctx.stroke();
  };
  dot(Math.floor((f.sel[0] / f.duration) * w));
  dot(Math.ceil((f.sel[1] / f.duration) * w));

  // 播放头
  if (!audio.paused || audio.currentTime > 0) {
    const px = clamp((audio.currentTime / f.duration) * w, 0, w);
    ctx.strokeStyle = '#2f3540';
    ctx.lineWidth = 1.2;
    ctx.beginPath();
    ctx.moveTo(px + 0.5, padTop);
    ctx.lineTo(px + 0.5, h - padBot);
    ctx.stroke();
  }
}

/* ---------------------------------------------------------- 波形交互 */
function tAt(x) {
  const f = activeFile();
  return f ? clamp((x / cv.clientWidth) * f.duration, 0, f.duration) : 0;
}
function xAt(t) {
  const f = activeFile();
  return f ? (t / f.duration) * cv.clientWidth : 0;
}

let drag = null;     // 'start' | 'end' | 'new'
let dragAnchor = 0, dragMoved = false, dragDownX = 0, dragOrig = [0, 0];

cv.addEventListener('pointerdown', (e) => {
  const f = activeFile();
  if (!f || !f.duration) return;
  try { cv.setPointerCapture(e.pointerId); } catch (_) {}
  const rect = cv.getBoundingClientRect();
  const x = e.clientX - rect.left;
  dragDownX = x; dragMoved = false;
  dragOrig = [...f.sel];
  el.waveHint.style.opacity = '0';

  const nearS = Math.abs(x - xAt(f.sel[0])) <= 9;
  const nearE = Math.abs(x - xAt(f.sel[1])) <= 9;
  if (nearS && nearE) drag = x < xAt(f.sel[0]) ? 'start' : 'end';
  else if (nearS) drag = 'start';
  else if (nearE) drag = 'end';
  else { drag = 'new'; dragAnchor = tAt(x); }
});

cv.addEventListener('pointermove', (e) => {
  const f = activeFile();
  if (!f) return;
  const rect = cv.getBoundingClientRect();
  const x = e.clientX - rect.left;

  if (!drag) {
    const near = Math.abs(x - xAt(f.sel[0])) <= 9 || Math.abs(x - xAt(f.sel[1])) <= 9;
    cv.style.cursor = near ? 'ew-resize' : 'crosshair';
    return;
  }
  if (Math.abs(x - dragDownX) > 3) dragMoved = true;
  const t = tAt(x);

  if (drag === 'start') f.sel[0] = clamp(t, 0, f.sel[1] - 0.05);
  else if (drag === 'end') f.sel[1] = clamp(t, f.sel[0] + 0.05, f.duration);
  else {
    f.sel[0] = Math.min(dragAnchor, t);
    f.sel[1] = Math.max(dragAnchor, t);
    if (f.sel[1] - f.sel[0] < 0.05) f.sel[1] = Math.min(f.duration, f.sel[0] + 0.05);
  }
  syncEditor();
  draw();
});

cv.addEventListener('pointerup', (e) => {
  const f = activeFile();
  const wasNew = drag === 'new';
  drag = null;
  cv.style.cursor = 'crosshair';
  if (!f) return;

  if (wasNew && !dragMoved) {
    f.sel = [...dragOrig];
    const rect = cv.getBoundingClientRect();
    try { audio.currentTime = tAt(e.clientX - rect.left); } catch (_) {}
  }
  syncEditor();
  draw();
  updateRowSub(f);
});

cv.addEventListener('pointercancel', () => { drag = null; });

/* ---------------------------------------------------------- 编辑器同步 */
function syncEditor() {
  const f = activeFile();
  if (!f) return;

  el.tStart.value = fmt(f.sel[0]);
  el.tEnd.value = fmt(f.sel[1]);
  const clip = Math.max(0, f.sel[1] - f.sel[0]);
  el.clipInfo.textContent =
    '保留 ' + fmt(clip) + '（' + clip.toFixed(2) + ' 秒）· 全长 ' + fmt(f.duration);

  el.gain.value = f.gain;
  const gpct = ((f.gain + 20) / 40) * 100;
  el.gain.style.background =
    'linear-gradient(90deg,#31c27c 0%,#31c27c ' + gpct + '%,#dde3e9 ' + gpct + '%,#dde3e9 100%)';
  el.gainVal.textContent = (f.gain > 0 ? '+' : '') + f.gain.toFixed(1) + ' dB';
  el.gainMul.textContent = '×' + gainLinear(f.gain).toFixed(2);
  if (A.gain) A.gain.gain.value = gainLinear(f.gain);

  document.querySelectorAll('.quick button').forEach((b) => {
    b.classList.toggle('on', Math.abs(parseFloat(b.dataset.g) - f.gain) < 0.01);
  });
}

function updateRowSub(f) {
  const row = el.list.querySelector('.row[data-id="' + f.id + '"]');
  if (!row) return;
  const sub = row.querySelector('.rsub');
  if (sub) sub.textContent = subLine(f);
}

/* ---------------------------------------------------------- 播放 */
async function ensureAudio() {
  if (!A.ctx) {
    const AC = window.AudioContext || window.webkitAudioContext;
    A.ctx = new AC();
    A.src = A.ctx.createMediaElementSource(audio);
    A.gain = A.ctx.createGain();
    A.src.connect(A.gain);
    A.gain.connect(A.ctx.destination);
    const f = activeFile();
    A.gain.gain.value = gainLinear(f ? f.gain : 0);
  }
  if (A.ctx.state === 'suspended') await A.ctx.resume();
}

async function togglePlay() {
  const f = activeFile();
  if (!f) return;
  await ensureAudio();
  if (!audio.paused) { audio.pause(); return; }
  const t = audio.currentTime;
  if (t < f.sel[0] - 0.01 || t >= f.sel[1] - 0.01) audio.currentTime = f.sel[0];
  try { await audio.play(); } catch (_) {}
}

async function playSelection() {
  const f = activeFile();
  if (!f) return;
  await ensureAudio();
  audio.currentTime = f.sel[0];
  try { await audio.play(); } catch (_) {}
}

el.play.addEventListener('click', togglePlay);
el.playSel.addEventListener('click', playSelection);
audio.addEventListener('play', () => { el.play.textContent = '❚❚'; });
audio.addEventListener('pause', () => { el.play.textContent = '▶'; });

/* ---------------------------------------------------------- 主循环 */
let lastT = -1, dirty = true;
function frame() {
  const f = activeFile();
  const t = audio.currentTime || 0;
  if (f && !audio.paused) {
    if (t >= f.sel[1] - 0.02) {
      if (el.loop.checked) { audio.currentTime = f.sel[0]; }
      else { audio.pause(); try { audio.currentTime = f.sel[1]; } catch (_) {} }
    }
  }
  if (Math.abs(t - lastT) > 0.0008 || dirty) {
    el.curTime.textContent = fmt(t);
    draw();
    lastT = t; dirty = false;
  }
  requestAnimationFrame(frame);
}

/* ---------------------------------------------------------- 列表事件 */
el.add.addEventListener('click', () => el.file.click());
el.file.addEventListener('change', (e) => {
  addFiles(e.target.files);
  e.target.value = '';
});

el.clear.addEventListener('click', () => {
  if (!FILES.length) return;
  audio.pause();
  FILES = [];
  activeId = null;
  el.progWrap.classList.add('hidden');
  el.editor.classList.add('hidden');
  render();
});

el.list.addEventListener('click', (e) => {
  const row = e.target.closest('.row');
  if (!row) return;
  const f = FILES.find((x) => x.id === row.dataset.id);
  if (!f) return;

  const act = e.target.closest('[data-act]');
  if (act && act.dataset.act === 'del') {
    e.stopPropagation();
    FILES = FILES.filter((x) => x.id !== f.id);
    if (activeId === f.id) {
      activeId = FILES.length ? FILES[0].id : null;
      audio.pause();
      if (activeId) loadAudio(activeFile());
    }
    render();
    return;
  }
  if (act && act.dataset.act === 'edit') {
    e.stopPropagation();
    selectFile(f.id);
    return;
  }
  if (e.target.classList.contains('ck')) {
    f.checked = e.target.checked;
    return;
  }
  selectFile(f.id);
});

// 拖入文件
window.addEventListener('dragover', (e) => e.preventDefault());
window.addEventListener('drop', (e) => {
  e.preventDefault();
  if (e.dataTransfer && e.dataTransfer.files) addFiles(e.dataTransfer.files);
});

/* ---------------------------------------------------------- 编辑控件 */
el.tStart.addEventListener('change', () => {
  const f = activeFile(); if (!f) return;
  const v = parseTime(el.tStart.value);
  if (v == null) { syncEditor(); return; }
  f.sel[0] = clamp(v, 0, f.sel[1] - 0.05);
  syncEditor(); draw(); updateRowSub(f);
});
el.tEnd.addEventListener('change', () => {
  const f = activeFile(); if (!f) return;
  const v = parseTime(el.tEnd.value);
  if (v == null) { syncEditor(); return; }
  f.sel[1] = clamp(v, f.sel[0] + 0.05, f.duration);
  syncEditor(); draw(); updateRowSub(f);
});
[el.tStart, el.tEnd].forEach((inp) =>
  inp.addEventListener('keydown', (e) => { if (e.key === 'Enter') inp.blur(); }));

document.querySelectorAll('[data-set]').forEach((b) =>
  b.addEventListener('click', () => {
    const f = activeFile(); if (!f) return;
    const t = audio.currentTime;
    if (b.dataset.set === 'start') f.sel[0] = clamp(t, 0, f.sel[1] - 0.05);
    else f.sel[1] = clamp(t, f.sel[0] + 0.05, f.duration);
    syncEditor(); draw(); updateRowSub(f);
  })
);

document.querySelectorAll('[data-nudge]').forEach((b) =>
  b.addEventListener('click', () => {
    const f = activeFile(); if (!f) return;
    const d = parseFloat(b.dataset.nudge);
    const t = audio.currentTime;
    if (Math.abs(t - f.sel[0]) <= Math.abs(t - f.sel[1]))
      f.sel[0] = clamp(f.sel[0] + d, 0, f.sel[1] - 0.05);
    else
      f.sel[1] = clamp(f.sel[1] + d, f.sel[0] + 0.05, f.duration);
    syncEditor(); draw(); updateRowSub(f);
  })
);

el.selAll.addEventListener('click', () => {
  const f = activeFile(); if (!f) return;
  f.sel = [0, f.duration];
  syncEditor(); draw(); updateRowSub(f);
});

el.gain.addEventListener('input', () => {
  const f = activeFile(); if (!f) return;
  f.gain = parseFloat(el.gain.value);
  syncEditor(); updateRowSub(f);
});

document.querySelectorAll('.quick button').forEach((b) =>
  b.addEventListener('click', () => {
    const f = activeFile(); if (!f) return;
    f.gain = parseFloat(b.dataset.g);
    syncEditor(); updateRowSub(f);
  })
);

document.addEventListener('keydown', (e) => {
  const tag = (e.target.tagName || '').toLowerCase();
  if (tag === 'input' || tag === 'select' || tag === 'textarea') return;
  if (e.code === 'Space') { e.preventDefault(); togglePlay(); }
});

/* ---------------------------------------------------------- 输出目录 */
async function initConfig() {
  try {
    const r = await fetch('/api/config');
    const j = await r.json();
    el.outDir.value = j.default_out || '';
  } catch (_) {
    el.outDir.value = '';
  }
}
initConfig();

el.pickDir.addEventListener('click', async () => {
  el.pickDir.disabled = true;
  const old = el.pickDir.textContent;
  el.pickDir.textContent = '选择中…';
  try {
    const r = await fetch('/api/pick_dir', { method: 'POST' });
    const j = await r.json();
    if (j.path) el.outDir.value = j.path;
  } catch (_) {
    toast('打开选择框失败，可直接粘贴路径', true);
  } finally {
    el.pickDir.disabled = false;
    el.pickDir.textContent = old;
  }
});

el.openDir.addEventListener('click', async () => {
  try {
    await fetch('/api/open_dir', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path: el.outDir.value.trim() }),
    });
  } catch (_) { toast('打开文件夹失败', true); }
});

/* ---------------------------------------------------------- 转换 */
function setOverall(done, total, curPct) {
  const pct = total ? clamp((done + (curPct || 0) / 100) / total * 100, 0, 100) : 0;
  el.progBar.style.width = pct.toFixed(1) + '%';
  el.progTxt.textContent = pct.toFixed(0) + '%';
}

function pollTask(taskId, onTick) {
  return new Promise((resolve) => {
    const timer = setInterval(async () => {
      try {
        const r = await fetch('/api/task/' + taskId);
        const j = await r.json();
        if (j.status === 'running') {
          onTick(j.progress || 0);
        } else {
          clearInterval(timer);
          resolve(j);
        }
      } catch (_) {
        clearInterval(timer);
        resolve({ status: 'error', message: '与后端失去联系' });
      }
    }, 300);
  });
}

async function convertAll() {
  if (busy) return;
  const targets = FILES.filter((f) => f.checked && f.status !== 'uploading' && f.status !== 'running');
  if (!targets.length) { toast('请先添加并勾选要转换的文件', true); return; }

  busy = true;
  el.go.disabled = true;
  el.progWrap.classList.remove('hidden');
  setOverall(0, targets.length, 0);

  const bitrate = parseInt(el.bitrate.value, 10) || 192;
  const outFmt = (el.format.value || 'wma').toLowerCase();
  const outDir = el.outDir.value.trim();
  let done = 0, okCount = 0;

  for (const f of targets) {
    f.status = 'running';
    f.progress = 0;
    f.error = null;
    render();

    try {
      const r = await fetch('/api/convert', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          id: f.id, start: f.sel[0], end: f.sel[1], gain: f.gain,
          bitrate, out_dir: outDir, fmt: outFmt,
        }),
      });
      const j = await r.json().catch(() => ({ error: '服务无响应' }));
      if (!r.ok) throw new Error(j.error || '转换启动失败');

      f.taskId = j.task_id;
      const res = await pollTask(j.task_id, (p) => {
        f.progress = p;
        setOverall(done, targets.length, p);
        updateRowState(f);
      });

      if (res.status === 'done') {
        f.status = 'done';
        f.progress = 100;
        okCount++;
      } else {
        f.status = 'error';
        f.error = res.message || '转换失败';
        toast((f.filename || '') + '：' + f.error, true);
      }
    } catch (e) {
      f.status = 'error';
      f.error = e.message || String(e);
      toast((f.filename || '') + '：' + f.error, true);
    }

    done++;
    setOverall(done, targets.length, 0);
    render();
  }

  setOverall(targets.length, targets.length, 0);
  el.progBar.style.width = '100%';
  el.progTxt.textContent = '100%';

  busy = false;
  el.go.disabled = false;
  toast(okCount === targets.length
    ? '全部转换完成，共 ' + okCount + ' 个文件'
    : '完成 ' + okCount + ' / ' + targets.length + ' 个');

  setTimeout(() => { el.progWrap.classList.add('hidden'); }, 2600);
}

function updateRowState(f) {
  const row = el.list.querySelector('.row[data-id="' + f.id + '"]');
  if (!row) return;
  const st = row.querySelector('.rstate');
  if (st) { st.textContent = (f.progress || 0).toFixed(0) + '%'; st.className = 'rstate run'; }
  const bar = row.querySelector('.miniBar i');
  if (bar) bar.style.width = (f.progress || 0) + '%';
  else {
    const mb = document.createElement('div');
    mb.className = 'miniBar';
    mb.innerHTML = '<i style="width:' + (f.progress || 0) + '%"></i>';
    row.appendChild(mb);
  }
}

el.go.addEventListener('click', convertAll);

/* ---------------------------------------------------------- 退出 */
el.quit.addEventListener('click', async () => {
  try {
    await fetch('/api/quit', { method: 'POST' });
  } catch (_) {}
  document.body.innerHTML =
    '<div style="display:grid;place-items:center;height:100vh;color:#8a9099;font-size:14px">' +
    '程序已退出，可以关闭此页面了</div>';
  setTimeout(() => window.close(), 200);
});

/* ---------------------------------------------------------- 启动 */
window.addEventListener('resize', () => { dirty = true; });
requestAnimationFrame(frame);
render();
