import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { createSignal, onCleanup, onMount, Show } from "solid-js";
import "./App.css";

type Package = {
  path: string; filename: string; name: string; format: string;
  version: string | null; description: string | null; size: number;
  action: string; available: boolean; requirement: string | null;
};
type Status = "idle" | "working" | "done" | "error";

function BoxIcon(props: { size?: number }) {
  return <svg width={props.size ?? 48} height={props.size ?? 48} viewBox="0 0 48 48" fill="none" aria-hidden="true">
    <path d="M24 4 43 14v20L24 44 5 34V14L24 4Z" fill="#72b88d" stroke="#397c53" stroke-width="2" stroke-linejoin="round"/>
    <path d="m5 14 19 11 19-11M24 25v19M15 9l19 11v8" stroke="#397c53" stroke-width="2" stroke-linejoin="round"/>
    <path d="m10 29 8 4" stroke="#e2f4e6" stroke-width="2" stroke-linecap="round"/>
  </svg>;
}
function FolderIcon() {
  return <svg width="20" height="20" viewBox="0 0 24 24" fill="none" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round"/></svg>;
}
function sizeLabel(bytes: number) {
  if (bytes < 1024) return bytes + " B";
  const units = ["KB", "MB", "GB", "TB"];
  let n = bytes / 1024, i = 0;
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
  return n.toLocaleString("es", { maximumFractionDigits: 1 }) + " " + units[i];
}

function App() {
  const [pkg, setPkg] = createSignal<Package>();
  const [status, setStatus] = createSignal<Status>("idle");
  const [message, setMessage] = createSignal("");
  const [tab, setTab] = createSignal<"details" | "contents" | "log">("details");
  const [contents, setContents] = createSignal("");
  const [confirmRun, setConfirmRun] = createSignal(false);
  const [loading, setLoading] = createSignal(false);
  const [dragging, setDragging] = createSignal(false);
  let request = 0;
  async function openFile(path: string) {
    if (status() === "working") return;
    const id = ++request;
    setLoading(true); setMessage(""); setContents(""); setStatus("idle"); setTab("details");
    try {
      const result = await invoke<Package>("inspect_file", { path });
      if (id === request) setPkg(result);
    } catch (e) {
      if (id === request) { setPkg(undefined); setMessage(String(e)); setStatus("error"); }
    } finally { if (id === request) setLoading(false); }
  }
  async function choose() {
    if (status() === "working") return;
    try {
      const path = await invoke<string | null>("choose_file");
      if (path) await openFile(path);
    } catch (e) { setMessage(String(e)); setStatus("error"); }
  }
  async function showContents() {
    const item = pkg();
    if (!item) return;
    setTab("contents");
    if (contents()) return;
    setContents("Cargando lista de archivos…");
    try {
      const result = await invoke<string>("package_contents", { path: item.path });
      if (pkg()?.path === item.path) setContents(result || "El paquete no contiene archivos.");
    } catch (e) {
      if (pkg()?.path === item.path) setContents(String(e));
    }
  }
  async function install() {
    const item = pkg();
    if (!item || !item.available || status() === "working") return;
    setConfirmRun(false); setStatus("working"); setMessage("La operación está en curso…"); setTab("log");
    try {
      const result = await invoke<{ output: string }>("install_file", { path: item.path });
      setMessage(result.output); setStatus("done");
    } catch (e) { setMessage(String(e)); setStatus("error"); }
  }
  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void invoke<string | null>("startup_file").then(path => { if (path && !disposed) void openFile(path); }).catch(() => {});
    void getCurrentWebview().onDragDropEvent(event => {
      if (event.payload.type === "enter" || event.payload.type === "over") setDragging(true);
      if (event.payload.type === "leave") setDragging(false);
      if (event.payload.type === "drop") {
        setDragging(false);
        if (event.payload.paths[0]) void openFile(event.payload.paths[0]);
      }
    }).then(fn => { if (disposed) fn(); else unlisten = fn; }).catch(() => {});
    onCleanup(() => { disposed = true; unlisten?.(); });
  });

  return <main class="window" classList={{ dragging: dragging() }}>
    <header class="toolbar">
      <div class="brand"><BoxIcon size={30}/><strong>LukiInstaller</strong></div>
      <button class="open" onClick={() => void choose()} disabled={status() === "working"}><FolderIcon/> Abrir archivo</button>
    </header>
    <section class="content">
      <Show when={pkg()} fallback={
        <div class="empty">
          <div class="hero-icon"><BoxIcon size={72}/></div>
          <h1>Instalador de aplicaciones</h1>
          <p>Abre un paquete de Linux o arrástralo aquí para ver sus detalles e instalarlo.</p>
          <button class="primary" onClick={() => void choose()} disabled={loading()}><FolderIcon/> {loading() ? "Analizando…" : "Seleccionar archivo"}</button>
          <div class="formats">DEB <span>·</span> RPM <span>·</span> Flatpak <span>·</span> AppImage <span>·</span> Ejecutables</div>
        </div>
      }>{item => <>
        <div class="package-header">
          <div class="package-icon"><BoxIcon size={54}/></div>
          <div class="package-title"><h1>{item().name}</h1><p>{item().filename}</p></div>
          <span class="badge">{item().format}</span>
        </div>
        <div class="tabs" role="tablist">
          <button role="tab" aria-selected={tab() === "details"} classList={{ active: tab() === "details" }} onClick={() => setTab("details")}>Detalles</button>
          <Show when={item().format === "DEB" || item().format === "RPM"}>
            <button role="tab" aria-selected={tab() === "contents"} classList={{ active: tab() === "contents" }} onClick={() => void showContents()}>Archivos</button>
          </Show>
          <button role="tab" aria-selected={tab() === "log"} classList={{ active: tab() === "log" }} onClick={() => setTab("log")}>Registro</button>
        </div>
        <Show when={tab() === "details"} fallback={<div class="log-panel" aria-live="polite">
          <pre>{tab() === "contents" ? contents() : message() || "Todavía no hay operaciones."}</pre>
        </div>}>
          <div class="details" role="tabpanel">
            <Show when={item().description}><p class="description">{item().description}</p></Show>
            <dl>
              <div><dt>Formato</dt><dd>{item().format}</dd></div>
              <Show when={item().version}><div><dt>Versión</dt><dd>{item().version}</dd></div></Show>
              <div><dt>Tamaño</dt><dd>{sizeLabel(item().size)}</dd></div>
              <div><dt>Ubicación</dt><dd class="path">{item().path}</dd></div>
            </dl>
            <Show when={item().requirement}><p class="notice">{item().requirement}</p></Show>
          </div>
        </Show>
      </>}</Show>
      <Show when={!pkg() && message()}><p class="notice" role="alert">{message()}</p></Show>
    </section>
    <footer class="footer">
      <div class="status" aria-live="polite">
        <Show when={status() === "working"}><span class="spinner"/> Procesando</Show>
        <Show when={status() === "done"}><span class="success">✓</span> Completado</Show>
        <Show when={status() === "error"}><span class="failure">●</span> Error</Show>
      </div>
      <Show when={pkg()}>{item =>
        <button class="primary" disabled={!item().available || status() === "working" || status() === "done" || loading()}
          onClick={() => item().action === "run" ? setConfirmRun(true) : void install()}>
          {item().action === "run" ? "Ejecutar script" : "Instalar"}
        </button>
      }</Show>
    </footer>
    <Show when={confirmRun()}>
      <div class="overlay"><section class="dialog" role="dialog" aria-modal="true" aria-labelledby="confirm-title">
        <h2 id="confirm-title">Ejecutar script</h2>
        <p>Este archivo se ejecutará con tu usuario y puede modificar tus archivos. Continúa solo si confías en su origen.</p>
        <div class="dialog-actions"><button onClick={() => setConfirmRun(false)}>Cancelar</button><button class="primary" onClick={() => void install()}>Ejecutar</button></div>
      </section></div>
    </Show>
  </main>;
}
export default App;
