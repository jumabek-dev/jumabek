(() => {
  'use strict';
  const B = [
    { tag: 'SKILLS', col: '#1f6f6b', n: [
      ['Any language', 'Write a skill in Rust, Python or Node. The protocol is the contract, not the runtime.'],
      ['One JSON line', 'One JSON line in on stdin, one JSON line out on stdout.'],
      ['Drop-in folder', 'Drop a binary into ~/.jumabek/skills. No need to recompile the agent; it is picked up at the next start.'],
      ['Own process', 'Every skill is a separate process, so a crash stays local.'],
      ['rss_parser', 'Illustrative example, as in the session above: with no skill for the task, Juma asks, writes it, checks it in a container and installs it.'] ] },
    { tag: 'SELF-BUILD', col: '#2b2a26', n: [
      ['Ask', 'With no matching skill, it says so. In manual mode it asks you, and only you, to approve the build.'],
      ['Write', 'A builder agent writes the skill and the files are laid out where the build expects them.'],
      ['Build', "Compiled or prepared in the skill's own language."],
      ['Preflight', 'A container with no network, a read-only filesystem, capped resources and dropped capabilities. A check, not a jail.'],
      ['Validate + install', 'Every declared method is called. Then it installs, snapshotted first. Errors go back to the model and it tries again.'] ] },
    { tag: 'MIND', col: '#a8661a', n: [
      ['Memory', 'SQLite with full-text search in English and Russian. Facts can be pinned or scoped.'],
      ['Topics', 'A conversation is split into sessions by topic, each with a title and a summary. The model can search them, go back to one, or correct a summary.'],
      ['Compression', 'When the transcript fills the configured share of the context, the oldest part is summarised by the cheapest model instead of dropped.'],
      ['Levels', 'Low, medium and high models, each with its own endpoint and protocol. Every role picks its own level.'],
      ['Cost meter', 'Tokens counted by the provider where it reports them, estimated locally where it does not. Cache hits are shown.'] ] },
    { tag: 'TEAM', col: '#7a3b69', n: [
      ['Orchestrator', 'The root agent. It plans, talks to you and delegates. It makes read-only calls itself.'],
      ['Roles', 'Reader, thinker, doer and builder. Each has its own model level and limits on what it may call. Only the builder writes skills.'],
      ['Live control', 'Attach to a running agent, message it, ask for status, pause, resume or stop it. Running agents survive a restart.'],
      ['Task board', 'A board shared among the agents. They can also ask each other questions.'],
      ['Narrowed rights', "A spawned agent's skill grant is never wider than its parent's, and apart from the orchestrator no agent may spawn a role that can do more than it can. Nesting stops at two levels."] ] },
    { tag: 'ALWAYS ON', col: '#2f5fa3', n: [
      ['Reminders', 'Reminders survive a restart.'],
      ['Cron', 'Schedules survive a restart.'],
      ['Folder watch', 'Watching a folder survives a restart too.'],
      ['Inbox', 'A loopback-only HTTP endpoint on 127.0.0.1 with per-caller tokens and grants. Inbox work runs unattended, inside its grant.'],
      ['Voice (half)', 'Optional. Run jumabek mic to test the microphone. The full round trip is not proven yet.', 1] ] },
    { tag: 'GUARD', col: '#b0302a', n: [
      ['Work modes', 'Manual (default), auto, plan and watch. Plan and watch only run methods declared read-only; watch never interrupts you.'],
      ['Hard rules', 'Dangerous commands, such as recursive deletes or disk formatting, are matched by the core, not by the model. You decide in manual mode, and they are refused in the other modes.'],
      ['Snapshots', 'Every install is snapshotted. Undo it with jumabek backups and jumabek restore.'],
      ['Grants do not widen', "A spawned agent's skill grant is never wider than its parent's, and apart from the orchestrator no agent may spawn a role that can do more than it can."],
      ['Not a jail', 'Preflight will not stop a malicious build script in a dependency. Auto mode acts without asking. Small local models often fail the JSON action format. Parallelism helps across skills, not within one.', 1] ] }
  ];
  const $ = (s) => document.querySelector(s);
  const W = 1500, H = 840, CX = 750, CY = 775;
  const ANG = [160, 132, 104, 76, 48, 20], RAD = [190, 275, 360, 445, 530];
  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const seen = new Set();
  let picked = null, branch = 0, tourTimer = null, tourI = 0;

  const fan = $('#fan'), tabs = $('#tabs'), list = $('#list'), detail = $('#detail');
  const stage = document.createElement('div'); stage.className = 'stage'; fan.appendChild(stage);
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`); stage.appendChild(svg);

  // Start from an ellipse (labels are wide), then let boxes push each other apart
  // so no two labels overlap at any branch or radius. Lines follow the final spots.
  const P = B.map((b, bi) => b.n.map((nd, ni) => {
    const a = ANG[bi] * Math.PI / 180, r = RAD[ni];
    return { x: CX + r * 1.15 * Math.cos(a), y: CY - r * 1.1 * Math.sin(a), w: nd[0].length * 9.6 + 30, h: 42 };
  }));
  const flat = P.flat(), home = flat.map((p) => [p.x, p.y]);
  for (let it = 0; it < 160; it++) {
    for (let i = 0; i < flat.length; i++) {
      const p = flat[i];
      p.x += (home[i][0] - p.x) * 0.03; p.y += (home[i][1] - p.y) * 0.03;
      for (let j = i + 1; j < flat.length; j++) {
        const q = flat[j], dx = q.x - p.x, dy = q.y - p.y;
        const ox = (p.w + q.w) / 2 + 8 - Math.abs(dx), oy = (p.h + q.h) / 2 + 6 - Math.abs(dy);
        if (ox > 0 && oy > 0) {
          if (oy < ox) { const m = oy / 2 * (dy < 0 ? -1 : 1); p.y -= m; q.y += m; }
          else { const m = ox / 2 * (dx < 0 ? -1 : 1); p.x -= m; q.x += m; }
        }
      }
      p.x = Math.max(p.w / 2 + 110, Math.min(W - p.w / 2 - 110, p.x));
      p.y = Math.max(40, Math.min(CY - 60, p.y));
    }
  }
  const pos = (bi, ni) => [P[bi][ni].x, P[bi][ni].y];

  // root
  const root = document.createElement('button');
  root.className = 'nd root'; root.textContent = 'JUMA'; root.type = 'button';
  root.style.left = CX / W * 100 + '%'; root.style.top = CY / H * 100 + '%';
  root.onclick = () => { stopTour(); reset(); };
  stage.appendChild(root);

  const fanNodes = [], lines = [];
  B.forEach((b, bi) => {
    let prev = [CX, CY];
    const ls = [];
    b.n.forEach((nd, ni) => {
      const [x, y] = pos(bi, ni);
      const ln = document.createElementNS(svg.namespaceURI, 'line');
      ln.setAttribute('x1', prev[0]); ln.setAttribute('y1', prev[1]); ln.setAttribute('x2', x); ln.setAttribute('y2', y);
      ln.setAttribute('stroke', b.col); ln.setAttribute('class', 'ln'); ln.dataset.b = bi; ln.dataset.n = ni;
      svg.appendChild(ln); ls.push(ln);
      const el = document.createElement('button');
      el.type = 'button'; el.className = 'nd' + (nd[2] ? ' dash' : '');
      el.style.cssText = `left:${x / W * 100}%;top:${y / H * 100}%;--c:${b.col};--d:${6 + (bi * 5 + ni) % 4}s;--o:-${((bi * 7 + ni * 3) % 9)}s`;
      el.textContent = nd[0]; el.dataset.b = bi; el.dataset.n = ni;
      el.onclick = () => { stopTour(); choose(bi, ni); };
      stage.appendChild(el); fanNodes.push(el);
      prev = [x, y];
    });
    lines.push(ls);
  });

  // tabs + list (narrow layout)
  B.forEach((b, bi) => {
    const t = document.createElement('button');
    t.type = 'button'; t.role = 'tab'; t.textContent = b.tag; t.style.setProperty('--c', b.col);
    t.setAttribute('aria-selected', bi === 0 ? 'true' : 'false');
    t.onclick = () => { stopTour(); branch = bi; picked = null; renderList(); markTabs(); };
    tabs.appendChild(t);
  });
  const markTabs = () => [...tabs.children].forEach((t, i) => t.setAttribute('aria-selected', i === branch ? 'true' : 'false'));
  function renderList() {
    list.innerHTML = '';
    const b = B[branch];
    b.n.forEach((nd, ni) => {
      const li = document.createElement('li'); li.style.setProperty('--c', b.col);
      if (picked && picked[0] === branch && picked[1] === ni) li.className = 'sel';
      const bt = document.createElement('button'); bt.type = 'button';
      bt.innerHTML = `<b></b><span></span>`; bt.firstChild.textContent = nd[0]; bt.lastChild.textContent = nd[1];
      bt.setAttribute('aria-expanded', li.className === 'sel');
      bt.onclick = () => { stopTour(); choose(branch, ni); };
      li.appendChild(bt); list.appendChild(li);
    });
  }

  function choose(bi, ni) {
    picked = [bi, ni]; branch = bi; seen.add(bi + ':' + ni);
    fanNodes.forEach((el) => {
      const same = +el.dataset.b === bi;
      el.classList.toggle('sel', same && +el.dataset.n === ni);
      el.classList.toggle('dim', !same);
      el.classList.toggle('seen', seen.has(el.dataset.b + ':' + el.dataset.n));
    });
    lines.forEach((ls, i) => ls.forEach((l, k) => l.classList.toggle('on', i === bi && k <= ni)));
    // camera: pan toward the branch (no scaling, no transform)
    const [x, y] = pos(bi, 2);
    pan(((W / 2) - (x + CX) / 2) * 0.12, ((H / 2) - (y + CY) / 2) * 0.12);
    const nd = B[bi].n[ni];
    detail.style.setProperty('--c', B[bi].col);
    detail.innerHTML = '<span class="tag"></span><h3></h3><p></p>';
    detail.children[0].textContent = B[bi].tag; detail.children[1].textContent = nd[0]; detail.children[2].textContent = nd[1];
    markTabs(); renderList(); progress();
  }
  function progress() {
    $('#count').textContent = `${seen.size} / 30`;
    $('#barfill').style.width = seen.size / 30 * 100 + '%';
  }
  function reset() {
    picked = null; seen.clear(); branch = 0;
    fanNodes.forEach((el) => el.classList.remove('sel', 'dim', 'seen'));
    lines.forEach((ls) => ls.forEach((l) => l.classList.remove('on')));
    pan(0, 0);
    detail.innerHTML = '<p class="muted">Pick a node.</p>';
    markTabs(); renderList(); progress();
  }
  function stopTour() { if (tourTimer) { clearInterval(tourTimer); tourTimer = null; $('#tour').textContent = 'Play tour'; } }
  $('#tour').onclick = () => {
    if (tourTimer) return stopTour();
    $('#tour').textContent = 'Stop tour'; tourI = 0;
    const step = () => {
      const bi = Math.floor(tourI / 5), ni = tourI % 5;
      choose(bi, ni); tourI++;
      if (tourI >= 30) stopTour();
    };
    step(); tourTimer = setInterval(step, 2200);
  };
  $('#reset').onclick = () => { stopTour(); reset(); };

  // keyboard: arrows move along a branch
  document.addEventListener('keydown', (e) => {
    if (!picked || !['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) return;
    if (!e.target.closest || !e.target.closest('#treewrap')) return;
    e.preventDefault();
    let [bi, ni] = picked;
    if (e.key === 'ArrowUp' || e.key === 'ArrowDown') ni = Math.max(0, Math.min(4, ni + (e.key === 'ArrowUp' ? 1 : -1)));
    else bi = (bi + (e.key === 'ArrowRight' ? -1 : 1) + 6) % 6;
    choose(bi, ni);
  });

  // install tabs
  document.querySelectorAll('.os button').forEach((b) => b.onclick = () => {
    document.querySelectorAll('.os button').forEach((x) => x.setAttribute('aria-selected', x === b));
    document.querySelectorAll('.cmds pre').forEach((p) => p.hidden = p.dataset.for !== b.dataset.os);
  });
  $('#copy').onclick = async (e) => {
    const t = document.querySelector('.cmds pre:not([hidden]) code').textContent;
    try { await navigator.clipboard.writeText(t); e.target.textContent = 'Copied'; } catch { e.target.textContent = 'Select and copy'; }
    setTimeout(() => (e.target.textContent = 'Copy'), 1500);
  };

  // Whole-pixel base positions: left/top and integer margins centre each node (no translate(-50%)).
  // The idle drift is a CSS keyframe animation (smooth, compositor-driven); the camera is a
  // translate-only pan that settles on whole device pixels. Nothing is ever scaled.
  const dpr = () => window.devicePixelRatio || 1;
  const snap = (v) => Math.round(v * dpr()) / dpr();
  let camT = null; // pan target in design units, or null
  function camPx() {
    const f = fan.clientWidth / W;
    return camT ? `translate(${snap(camT[0] * f)}px,${snap(camT[1] * f)}px)` : '';
  }
  function layout() {
    const w = fan.clientWidth, h = fan.clientHeight;
    if (!w) return;
    [root, ...fanNodes].forEach((el) => {
      el.style.left = snap(+el.dataset.fx * w) + 'px'; el.style.top = snap(+el.dataset.fy * h) + 'px';
      el.style.marginLeft = -Math.round(el.offsetWidth / 2) + 'px'; el.style.marginTop = -Math.round(el.offsetHeight / 2) + 'px';
    });
    stage.style.transform = camPx();
  }
  function pan(tx, ty) {
    camT = tx || ty ? [tx, ty] : null;
    stage.style.transform = camPx(); // target is already on whole device pixels; the CSS transition eases there
  }
  root.dataset.fx = CX / W; root.dataset.fy = CY / H;
  fanNodes.forEach((el) => {
    const [x, y] = pos(+el.dataset.b, +el.dataset.n);
    el.dataset.fx = x / W; el.dataset.fy = y / H;
  });
  new ResizeObserver(layout).observe(fan);
  layout();

  renderList(); progress();
})();
