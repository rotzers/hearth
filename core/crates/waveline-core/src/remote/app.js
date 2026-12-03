// Waveline LAN remote. Polls status once a second; everything else is a button press.
"use strict";

const $ = (id) => document.getElementById(id);
let status = null;
let seeking = false;
let artFor = undefined;
let queueKey = "";

async function api(path, body) {
  const opts = body === undefined
    ? { credentials: "same-origin" }
    : { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json", "X-Waveline": "1" }, body: JSON.stringify(body) };
  const r = await fetch(path, opts);
  if (r.status === 401 && path !== "/api/login") { showLogin(); throw new Error("login"); }
  return r;
}

const command = (cmd, extra = {}) => api("/api/command", { cmd, ...extra }).catch(() => {});

function fmt(s) {
  if (!s || s < 0) return "0:00";
  s = Math.floor(s);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function showLogin() {
  $("app").classList.add("hidden");
  $("login").classList.remove("hidden");
  $("pin").focus();
}

function showApp() {
  $("login").classList.add("hidden");
  $("app").classList.remove("hidden");
}

async function login() {
  $("error").textContent = "";
  const r = await api("/api/login", { pin: $("pin").value.trim() });
  if (r.ok) { showApp(); poll(); return; }
  const e = await r.json().catch(() => ({}));
  $("error").textContent = e.error || "Could not connect";
}

function li(main, sub, onTap, buttons = [], current = false) {
  const el = document.createElement("li");
  if (current) el.className = "current";
  const t = document.createElement("div");
  t.className = "t";
  const a = document.createElement("div"); a.textContent = main;
  const b = document.createElement("div"); b.className = "sub"; b.textContent = sub || "";
  t.append(a, b);
  t.addEventListener("click", onTap);
  el.append(t);
  for (const [label, fn] of buttons) {
    const btn = document.createElement("button");
    btn.textContent = label;
    btn.addEventListener("click", fn);
    el.append(btn);
  }
  return el;
}

async function refreshQueue() {
  const r = await api("/api/queue");
  const q = await r.json();
  const ul = $("queue");
  ul.replaceChildren(...q.map((e, i) =>
    li(e.title || "Unknown", e.artist, () => command("jump", { value: i }), [], i === status.queue_index)));
}

async function poll() {
  try {
    const r = await api("/api/status");
    status = await r.json();
    showApp();
  } catch { return; }
  const s = status;
  $("title").textContent = s.title || "Nothing playing";
  $("artist").textContent = [s.artist, s.album].filter(Boolean).join(" — ");
  $("toggle").textContent = s.state === "playing" ? "⏸" : "▶";
  $("seek").max = s.duration || 1;
  if (!seeking) $("seek").value = s.position || 0;
  $("pos").textContent = fmt(s.position);
  $("dur").textContent = fmt(s.duration);
  if (document.activeElement !== $("volume")) $("volume").value = s.volume;
  if (s.track_id !== artFor) {
    artFor = s.track_id;
    // Shown once it loads; the note placeholder stays when there's no cover.
    $("art").classList.add("hidden");
    if (s.track_id != null) $("art").src = `/api/artwork?id=${s.track_id}`;
    else $("art").removeAttribute("src");
  }
  const key = `${s.queue_index}/${s.queue_len}/${s.track_id}`;
  if (key !== queueKey) { queueKey = key; refreshQueue().catch(() => {}); }
}

let searchTimer;
$("q").addEventListener("input", () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(async () => {
    const q = $("q").value.trim();
    if (!q) { $("results").replaceChildren(); return; }
    const r = await api(`/api/search?q=${encodeURIComponent(q)}`);
    const tracks = await r.json();
    $("results").replaceChildren(...tracks.map((t) => li(t.title, [t.artist, t.album].filter(Boolean).join(" — "),
      () => command("play_tracks", { ids: [t.id] }),
      [["Next", () => command("play_next", { ids: [t.id] })], ["+", () => command("add", { ids: [t.id] })]])));
  }, 250);
});

$("art").addEventListener("load", () => $("art").classList.remove("hidden"));
$("art").addEventListener("error", () => $("art").classList.add("hidden"));
$("go").addEventListener("click", login);
$("pin").addEventListener("keydown", (e) => { if (e.key === "Enter") login(); });
$("toggle").addEventListener("click", () => command("toggle").then(poll));
$("next").addEventListener("click", () => command("next").then(poll));
$("prev").addEventListener("click", () => command("previous").then(poll));
$("seek").addEventListener("input", () => { seeking = true; $("pos").textContent = fmt(+$("seek").value); });
$("seek").addEventListener("change", () => { command("seek", { value: +$("seek").value }).then(() => { seeking = false; poll(); }); });
$("volume").addEventListener("change", () => command("volume", { value: +$("volume").value }));

poll();
setInterval(() => { if (!document.hidden && status) poll(); }, 1000);
