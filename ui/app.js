// VIS-EMU frontend: talks to the Rust side through Tauri commands.
const { invoke } = window.__TAURI__.core;
const { open } = window.__TAURI__.dialog;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const canvas = $("screen");
const ctx = canvas.getContext("2d");

let running = false;
let lastSeq = 0;
let inFlight = false;
let frames = 0;
let fpsStamp = performance.now();
let baseStatus = "";

// ---- status + toast ------------------------------------------------------
function setPill(kind, text) {
  $("pill").className = "pill " + kind;
  $("pill-text").textContent = text;
}
let toastTimer;
function toast(msg, isErr = false, ms = 6000) {
  const t = $("toast");
  t.textContent = msg;
  t.className = "toast" + (isErr ? " err" : "");
  clearTimeout(toastTimer);
  if (ms > 0) toastTimer = setTimeout(() => t.classList.add("hidden"), ms);
}

// ---- loading a game --------------------------------------------------------
async function loadGame(path) {
  if (running) {
    toast("A game is already running. Close and reopen VIS-EMU to load another one (for now).", true);
    return;
  }
  setPill("idle", "Loading…");
  try {
    baseStatus = await invoke("load_content", { path });
    running = true;
    $("empty").classList.add("hidden");
    $("screen-wrap").classList.remove("hidden");
    setPill("run", baseStatus);
    requestAnimationFrame(pump);
  } catch (e) {
    setPill("err", "Couldn't load");
    toast(String(e), true, 0);
  }
}

async function pickFile() {
  const picked = await open({
    multiple: false,
    filters: [{ name: "3DS content", extensions: ["3dsx", "cxi", "cci", "3ds", "app", "elf", "z3dsx", "zcxi", "zcci"] }],
  });
  if (picked) loadGame(Array.isArray(picked) ? picked[0] : picked);
}

// ---- video -------------------------------------------------------------------
async function pump() {
  if (!running) return;
  if (!inFlight) {
    inFlight = true;
    try {
      const buf = await invoke("get_frame", { lastSeq });
      if (buf.byteLength > 12) {
        const dv = new DataView(buf);
        lastSeq = dv.getUint32(0, true);
        const w = dv.getUint32(4, true);
        const h = dv.getUint32(8, true);
        if (canvas.width !== w || canvas.height !== h) {
          canvas.width = w;
          canvas.height = h;
          $("screen-wrap").style.aspectRatio = `${w} / ${h}`;
        }
        ctx.putImageData(new ImageData(new Uint8ClampedArray(buf, 12, w * h * 4), w, h), 0, 0);
        frames++;
      }
    } catch (e) {
      console.error(e);
    }
    inFlight = false;
  }
  const now = performance.now();
  if (now - fpsStamp >= 1000) {
    setPill("run", `${baseStatus} · showing ${frames} fps`);
    frames = 0;
    fpsStamp = now;
  }
  requestAnimationFrame(pump);
}

// ---- input -------------------------------------------------------------------
// bit N = libretro joypad id N: 0=B 1=Y 2=Select 3=Start 4=Up 5=Down 6=Left 7=Right 8=A 9=X 10=L 11=R
const KEYMAP = {
  KeyZ: 0, KeyA: 1, ShiftLeft: 2, ShiftRight: 2, Enter: 3,
  ArrowUp: 4, ArrowDown: 5, ArrowLeft: 6, ArrowRight: 7,
  KeyX: 8, KeyS: 9, KeyQ: 10, KeyW: 11,
};
let mask = 0;
function onKey(e, down) {
  if (e.code === "KeyF" && down && !e.repeat) { toggleFull(); return; }
  const bit = KEYMAP[e.code];
  if (bit === undefined) return;
  e.preventDefault();
  const next = down ? mask | (1 << bit) : mask & ~(1 << bit);
  if (next !== mask) {
    mask = next;
    invoke("set_input", { mask }).catch(() => {});
  }
}
window.addEventListener("keydown", (e) => onKey(e, true));
window.addEventListener("keyup", (e) => onKey(e, false));
window.addEventListener("blur", () => { mask = 0; invoke("set_input", { mask }).catch(() => {}); });

// ---- misc UI -----------------------------------------------------------------
function toggleFull() {
  if (document.fullscreenElement) document.exitFullscreen();
  else document.documentElement.requestFullscreen().catch(() => {});
}
$("btn-open").addEventListener("click", pickFile);
$("btn-full").addEventListener("click", toggleFull);
$("btn-help").addEventListener("click", () => $("help").classList.toggle("hidden"));
$("btn-help-close").addEventListener("click", () => $("help").classList.add("hidden"));
$("screen-wrap").addEventListener("dblclick", toggleFull);

// drag & drop (Tauri delivers real file paths)
listen("tauri://drag-enter", () => document.body.classList.add("dragging"));
listen("tauri://drag-leave", () => document.body.classList.remove("dragging"));
listen("tauri://drag-drop", (e) => {
  document.body.classList.remove("dragging");
  const paths = e.payload && e.payload.paths;
  if (paths && paths.length) loadGame(paths[0]);
});
