export function bindCareerReplays(getUser, readChapterReplays) {
  const panel = document.getElementById("career-replays");
  const list = document.getElementById("career-replay-list");
  const player = document.getElementById("career-replay-player");
  const canvas = document.getElementById("career-replay-map");
  const slider = document.getElementById("career-replay-time");
  const summary = document.getElementById("career-replay-frame");
  const play = document.getElementById("career-replay-play");
  const opener = document.getElementById("career-replays-open");
  const stats = document.getElementById("career-stats");
  const statsButton = document.getElementById("career-stats-open");
  let replay = null;
  let timer = null;

  function stop() {
    clearInterval(timer);
    timer = null;
    play.textContent = "Play";
  }

  function draw() {
    if (!replay) return;
    const at = Number(slider.value);
    const context = canvas.getContext("2d");
    const { width, height } = canvas;
    const point = frame => [18 + frame[1] / 1000 * (width - 36), 18 + frame[2] / 1000 * (height - 36)];
    context.fillStyle = "#10213a";
    context.fillRect(0, 0, width, height);
    context.strokeStyle = "#304967";
    context.lineWidth = 1;
    context.beginPath();
    for (let cell = 1; cell < 5; cell++) {
      const x = width * cell / 5, y = height * cell / 5;
      context.moveTo(x, 0); context.lineTo(x, height);
      context.moveTo(0, y); context.lineTo(width, y);
    }
    context.stroke();
    let visible = 0;
    context.beginPath();
    context.moveTo(...point(replay.frames[0]));
    while (visible + 1 < replay.frames.length && replay.frames[visible + 1][0] <= at) {
      context.lineTo(...point(replay.frames[++visible]));
    }
    context.lineWidth = 3;
    context.strokeStyle = "#8cd9ff";
    context.stroke();
    const frame = replay.frames[visible];
    context.beginPath();
    context.arc(...point(frame), 6, 0, Math.PI * 2);
    context.fillStyle = "#ffda76";
    context.fill();
    summary.textContent = `${Math.floor(at / 60)}:${String(at % 60).padStart(2, "0")} · ${frame[3]} health · ${frame[4]} shield`;
  }

  function select(record) {
    stop();
    replay = record;
    slider.max = String(record.frames.at(-1)[0]);
    slider.value = "0";
    player.hidden = false;
    draw();
    play.focus();
  }

  function showStats() {
    stop();
    replay = null;
    player.hidden = true;
    panel.hidden = true;
    stats.hidden = false;
    statsButton.setAttribute("aria-pressed", "true");
    opener.setAttribute("aria-pressed", "false");
  }

  statsButton.addEventListener("click", showStats);
  opener.addEventListener("click", () => {
    if (!panel.hidden) return;
    panel.hidden = false;
    stats.hidden = true;
    statsButton.setAttribute("aria-pressed", "false");
    opener.setAttribute("aria-pressed", "true");
    const records = readChapterReplays(getUser());
    list.replaceChildren();
    document.getElementById("career-replay-empty").hidden = records.length > 0;
    for (const record of records) {
      const button = document.createElement("button");
      button.type = "button";
      const result = record.won ? "Win" : record.place > 0 ? `#${record.place}` : "Completed";
      button.textContent = `${new Date(record.date).toLocaleString()} · ${record.mode} · ${result} · ${record.eliminations} eliminations`;
      button.addEventListener("click", () => select(record));
      list.append(button);
    }
  });

  slider.addEventListener("input", () => { stop(); draw(); });
  play.addEventListener("click", () => {
    if (!replay) return;
    if (timer !== null) { stop(); return; }
    if (slider.value === slider.max) slider.value = "0";
    const first = Number(slider.value);
    const started = performance.now();
    play.textContent = "Pause";
    timer = setInterval(() => {
      slider.value = String(Math.min(Number(slider.max), first + Math.floor((performance.now() - started) / 1000)));
      draw();
      if (slider.value === slider.max) stop();
    }, 200);
  });
  return showStats;
}
