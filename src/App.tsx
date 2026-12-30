import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { createEffect, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import "./App.css";

type Package = {
  path: string; filename: string; name: string; format: string;
  version: string | null; description: string | null; size: number;
  action: string; available: boolean; requirement: string | null;
  logo: string | null;
};
type Status = "idle" | "working" | "done" | "error";
type Tab = "details" | "contents" | "output";
type LogLine = { line: string; stream: "stdout" | "stderr" | "system" };

function BoxIcon(props: { size?: number }) {
  return <svg width={props.size ?? 48} height={props.size ?? 48} viewBox="0 0 48 48" fill="none" aria-hidden="true">
    <path d="M24 4 43 14v20L24 44 5 34V14L24 4Z" fill="#72b88d" stroke="#397c53" stroke-width="2" stroke-linejoin="round" />
    <path d="m5 14 19 11 19-11M24 25v19M15 9l19 11v8" stroke="#397c53" stroke-width="2" stroke-linejoin="round" />
    <path d="m10 29 8 4" stroke="#e2f4e6" stroke-width="2" stroke-linecap="round" />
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
  const [tab, setTab] = createSignal<Tab>("details");
  const [loading, setLoading] = createSignal(false);
  const [dragging, setDragging] = createSignal(false);
  const [confirmRun, setConfirmRun] = createSignal(false);
  const [logLines, setLogLines] = createSignal<LogLine[]>([]);
  const [contents, setContents] = createSignal<string>();
  const [contentsLoading, setContentsLoading] = createSignal(false);
  const [contentsError, setContentsError] = createSignal("");
  let request = 0;
  let contentsRequest = 0;
  let logBox: HTMLDivElement | undefined;

  createEffect(() => {
    logLines();
    if (logBox) logBox.scrollTop = logBox.scrollHeight;
  });

  function resetOutput() {
    contentsRequest++;
    setLogLines([]);
    setMessage("");
    setContents(undefined);
    setContentsError("");
    setContentsLoading(false);
    setTab("details");
  }

  async function openFile(path: string) {
    if (status() === "working") return;
    const id = ++request;
    setLoading(true);
    resetOutput();
    setStatus("idle");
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

  async function install() {
    const item = pkg();
    if (!item || !item.available || status() === "working") return;
    setConfirmRun(false);
    setStatus("working");
    setMessage("");
    setLogLines([]);
    setTab("output");
    setLoading(true);
    let unlisten: (() => void) | undefined;
    try {
      // Register before invoking so no line emitted during startup is lost.
      unlisten = await listen<LogLine>("install-output", event => {
        setLogLines(lines => [...lines, event.payload]);
      });
      const result = await invoke<{ output: string }>("install_file", { path: item.path });
      setStatus("done");
      setLogLines(lines => [...lines, { line: "Operación completada correctamente.", stream: "system" }]);
      setMessage(result.output);
    } catch (e) {
      const text = String(e);
      setMessage(text);
      setStatus("error");
      if (logLines().length > 0) {
        setLogLines(lines => [...lines, { line: `✗ ${text.split("\n")[0]}`, stream: "stderr" }]);
      } else {
        setLogLines([{ line: text, stream: "stderr" }]);
      }
    } finally {
      unlisten?.();
      setLoading(false);
    }
  }

  async function showContents() {
    setTab("contents");
    const item = pkg();
    if (!item || contents() !== undefined || contentsLoading()) return;
    const id = ++contentsRequest;
    setContentsLoading(true);
    setContentsError("");
    try {
      const text = await invoke<string>("package_contents", { path: item.path });
      if (id === contentsRequest) setContents(text);
    } catch (e) {
      if (id === contentsRequest) setContentsError(String(e));
    } finally {
      if (id === contentsRequest) setContentsLoading(false);
    }
  }

  function reset() {
    if (status() === "working") return;
    request++;
    setPkg(undefined);
    setStatus("idle");
    setConfirmRun(false);
    resetOutput();
  }

  onMount(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    invoke<string | null>("startup_file").then(path => { if (path && !disposed) openFile(path); }).catch(() => {});
    getCurrentWebview().onDragDropEvent(event => {
      if (event.payload.type === "enter" || event.payload.type === "over") setDragging(true);
      if (event.payload.type === "leave") setDragging(false);
      if (event.payload.type === "drop") {
        setDragging(false);
        if (event.payload.paths[0]) openFile(event.payload.paths[0]);
      }
    }).then(fn => { if (disposed) fn(); else unlisten = fn; }).catch(() => {});
    onCleanup(() => { disposed = true; unlisten?.(); });
  });

  return <main class="window" classList={{ dragging: dragging() }}>
    <header class="toolbar">
      <div class="brand"><BoxIcon size={20} /><span>LukiInstaller</span></div>
      <button class="open" onClick={() => void choose()} disabled={status() === "working" || loading()}>
        <FolderIcon /> Abrir paquete
      </button>
    </header>
    <section class="content">
      <Show when={pkg()} fallback={
        <div class="empty">
          <div class="hero-icon"><BoxIcon size={64}/></div>
          <h1>Instalador de aplicaciones</h1>
          <p>Abre un paquete de Linux o arrástralo aquí para ver sus detalles e instalarlo.</p>
          <button class="primary" onClick={() => void choose()} disabled={status() === "working" || loading()}>
            <FolderIcon /> Abrir paquete
          </button>
          <p class="formats"><span>DEB</span>·<span>RPM</span>·<span>Flatpak</span>·<span>AppImage</span>·<span>Ejecutables</span>·<span>Scripts</span></p>
        </div>
      }>{item => <>
        <div class="package-header">
          <div class="package-icon">
            <Show when={item().logo} fallback={<BoxIcon size={42}/>}>
              <img class="package-logo" src={item().logo ?? ""} alt={`Logo de ${item().name}`} />
            </Show>
          </div>
          <div class="package-title">
            <h1>{item().name}</h1>
            <p>{item().filename}</p>
          </div>
          <span class="badge">{item().format}</span>
        </div>
        <Show when={status() !== "working"}>
          <div class="tabs" role="tablist">
            <button role="tab" aria-selected={tab() === "details"} classList={{ active: tab() === "details" }} onClick={() => setTab("details")}>Detalles</button>
            <Show when={item().format === "DEB" || item().format === "RPM"}>
              <button role="tab" aria-selected={tab() === "contents"} classList={{ active: tab() === "contents" }} onClick={() => void showContents()}>Archivos</button>
            </Show>
            <Show when={logLines().length > 0}>
              <button role="tab" aria-selected={tab() === "output"} classList={{ active: tab() === "output" }} onClick={() => setTab("output")}>Salida</button>
            </Show>
          </div>
        </Show>
        <Show when={tab() === "details" && status() !== "working"}>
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
        <Show when={tab() === "contents" && status() !== "working"}>
          <div class="contents" role="tabpanel">
            <Show when={contentsLoading()}><p class="contents-status">Leyendo el contenido del paquete...</p></Show>
            <Show when={!contentsLoading() && contentsError()}><p class="notice">{contentsError()}</p></Show>
            <Show when={!contentsLoading() && !contentsError() && contents() !== undefined}>
              <pre>{contents()}</pre>
            </Show>
          </div>
        </Show>
        <Show when={status() === "working" || tab() === "output"}>
          <div class="log-panel" classList={{ standalone: status() === "working" }} role="tabpanel" aria-live="polite" aria-label="Salida de la instalación">
            <div class="log-head">
              <Show when={status() === "working"} fallback={<span>{status() === "done" ? "Instalación completada" : "Salida"}</span>}>
                <span class="spinner"/> <span>Instalando...</span>
              </Show>
            </div>
            <div class="log-scroll" ref={logBox}>
              <For each={logLines()}>{entry =>
                <span class="log-line" classList={{ stderr: entry.stream === "stderr", system: entry.stream === "system" }}>{entry.line}</span>
              }</For>
            </div>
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
        <div class="actions">
          <button class="primary" disabled={!item().available || status() === "working" || status() === "done" || loading()}
            onClick={() => item().action === "run" ? setConfirmRun(true) : void install()}>
            {item().action === "run" ? "Ejecutar script" : "Instalar"}
          </button>
          <button class="secondary" onClick={reset} disabled={status() === "working"}>Cerrar</button>
        </div>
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
