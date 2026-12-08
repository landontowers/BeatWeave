import { backendIpc } from '../ipc/client';

let installed = false;

export function logUiEvent(level: 'INFO' | 'WARN' | 'ERROR' | 'PERF', category: string, message: string): void {
  void backendIpc.diagLogEvent(level, category, message).catch(() => {
    // Running outside Tauri WebView
  });
}

export function logUiPerf(category: string, durationMs: number, detail = ''): void {
  const msg = detail ? `duration_ms=${Math.round(durationMs)} ${detail}` : `duration_ms=${Math.round(durationMs)}`;
  logUiEvent('PERF', category, msg);
}

export function installGlobalErrorHandlers(): () => void {
  if (installed || typeof window === 'undefined') return () => {};
  installed = true;

  const onError = (event: ErrorEvent) => {
    const loc = event.filename ? ` (${event.filename}:${event.lineno}:${event.colno})` : '';
    logUiEvent('ERROR', 'ui.error', `${event.message || 'Uncaught error'}${loc}`);
  };

  const onRejection = (event: PromiseRejectionEvent) => {
    const reason = event.reason instanceof Error ? event.reason.message : String(event.reason);
    logUiEvent('ERROR', 'ui.rejection', reason);
  };

  window.addEventListener('error', onError);
  window.addEventListener('unhandledrejection', onRejection);

  return () => {
    window.removeEventListener('error', onError);
    window.removeEventListener('unhandledrejection', onRejection);
    installed = false;
  };
}
