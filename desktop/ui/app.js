const modeEl = document.getElementById("mode");
const levelEl = document.getElementById("level");
const levelRow = document.getElementById("level-row");
const inputEl = document.getElementById("input");
const outputEl = document.getElementById("output");
const runEl = document.getElementById("run");
const statusEl = document.getElementById("status");
const dropzoneEl = document.getElementById("dropzone");

let outputEdited = false;

function deriveOutput(input, mode) {
  if (!input) return "";
  if (mode === "compress") return input + ".rcz";
  return input.endsWith(".rcz") ? input.slice(0, -4) : input + ".out";
}

function refreshMode() {
  const compress = modeEl.value === "compress";
  levelRow.style.display = compress ? "" : "none";
  runEl.textContent = compress ? "Kompres" : "Dekompresi";
  if (!outputEdited) outputEl.value = deriveOutput(inputEl.value.trim(), modeEl.value);
}

modeEl.addEventListener("change", refreshMode);
inputEl.addEventListener("input", () => {
  if (!outputEdited) outputEl.value = deriveOutput(inputEl.value.trim(), modeEl.value);
});
outputEl.addEventListener("input", () => {
  outputEdited = true;
});

function showError(message) {
  statusEl.textContent = "Gagal: " + message;
  statusEl.className = "error";
}

async function run() {
  const input = inputEl.value.trim();
  const output = outputEl.value.trim() || deriveOutput(input, modeEl.value);
  if (!input || !output) {
    showError("input belum diisi");
    return;
  }
  if (!window.__TAURI__) {
    showError("backend Tauri tidak tersedia (halaman dibuka di browser biasa)");
    return;
  }
  runEl.disabled = true;
  statusEl.className = "";
  statusEl.textContent = "Memproses…";
  try {
    const cmd = modeEl.value;
    const args =
      cmd === "compress"
        ? { input, output, level: Number(levelEl.value) }
        : { input, output };
    const s = await window.__TAURI__.core.invoke(cmd, args);
    const pct =
      s.input_size > 0
        ? ((1 - s.output_size / s.input_size) * 100).toFixed(1)
        : "0.0";
    statusEl.textContent =
      `Selesai.\nUkuran ${s.input_size} -> ${s.output_size} byte (${pct}% tersimpan)\n` +
      `Waktu ${s.elapsed_ms} ms (${s.throughput_mib_s.toFixed(1)} MiB/s)`;
  } catch (e) {
    showError(e);
  } finally {
    runEl.disabled = false;
  }
}

runEl.addEventListener("click", run);

// Drag & drop native Tauri: payload.paths berisi path filesystem asli.
if (window.__TAURI__) {
  const win = window.__TAURI__.window.getCurrentWindow();
  win.onDragDropEvent((event) => {
    const p = event.payload;
    dropzoneEl.classList.toggle("over", p.type === "over" || p.type === "enter");
    if (p.type === "drop" && p.paths && p.paths.length > 0) {
      inputEl.value = p.paths[0];
      outputEdited = false;
      refreshMode();
    }
  }).catch(() => {});
}

refreshMode();
