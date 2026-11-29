/**
 * Reports playback to the Android shell, which shows the media notification and lock-screen
 * controls and keeps the app running in the background, and takes its commands back.
 * Desktop has no bridge, so everything here does nothing there.
 */

/** The object the Android shell adds to the webview (`addJavascriptInterface`). */
interface AndroidMediaBridge {
  update(stateJson: string): void;
  setFullscreen(on: boolean, landscape: boolean): void;
}

declare global {
  interface Window {
    TorrentPlayerAndroid?: AndroidMediaBridge;
    /** Called by the Android shell for notification, lock-screen, and headset buttons. */
    __torrentPlayerMedia?: (action: string, arg?: number) => void;
    /** Called by the Android shell for the Back button; `false` when there is nothing to undo. */
    __torrentPlayerBack?: () => boolean;
  }
}

/** Running in the Android app, which has no folder pickers or FFmpeg programs. */
export const isAndroid = typeof window !== 'undefined' && window.TorrentPlayerAndroid !== undefined;

export type NativeState = 'playing' | 'paused' | 'stopped';

export interface NativeMediaInfo {
  title: string;
  subtitle: string | null;
  hasNext: boolean;
}

export interface NativeMediaHandlers {
  next?: () => void;
}

/** The state sent to the shell; times in milliseconds, -1 while the duration is unknown. */
export function nativeStatePayload(
  state: NativeState,
  info: NativeMediaInfo,
  media: { currentTime: number; duration: number; playbackRate: number },
): string {
  const ms = (secs: number): number => (Number.isFinite(secs) ? Math.round(secs * 1000) : -1);
  return JSON.stringify({
    state,
    title: info.title,
    subtitle: info.subtitle,
    hasNext: info.hasNext,
    positionMs: Math.max(0, ms(media.currentTime)),
    durationMs: ms(media.duration),
    rate: media.playbackRate,
  });
}

/** Runs a command from the shell against the media element. */
export function runNativeAction(
  media: HTMLMediaElement,
  handlers: NativeMediaHandlers,
  action: string,
  arg?: number,
): void {
  switch (action) {
    case 'play':
      void media.play().catch(() => undefined);
      break;
    case 'pause':
      media.pause();
      break;
    case 'next':
      handlers.next?.();
      break;
    case 'previous':
      media.currentTime = 0;
      break;
    case 'seekTo':
      if (arg !== undefined && Number.isFinite(arg)) {
        media.currentTime = Math.max(0, arg / 1000);
      }
      break;
    default:
      break;
  }
}

/**
 * Tells the shell when the page enters or leaves fullscreen: the WebView cannot hide the
 * system bars or lock the orientation itself. Returns a function that stops following.
 */
export function followNativeFullscreen(landscape: () => boolean): () => void {
  const bridge = window.TorrentPlayerAndroid;
  if (!bridge) {
    return () => undefined;
  }
  const changed = (): void => {
    const on = document.fullscreenElement !== null;
    bridge.setFullscreen(on, on && landscape());
  };
  document.addEventListener('fullscreenchange', changed);
  return () => {
    document.removeEventListener('fullscreenchange', changed);
  };
}

/**
 * Starts reporting `media` to the shell. Returns a function that stops reporting and tells the
 * shell playback stopped. `info` is read on every report, so it may change.
 */
export function attachNativeMedia(
  media: HTMLMediaElement,
  info: () => NativeMediaInfo,
  handlers: NativeMediaHandlers,
): () => void {
  const bridge = window.TorrentPlayerAndroid;
  if (!bridge) {
    return () => undefined;
  }
  const send = (state: NativeState): void => {
    try {
      bridge.update(nativeStatePayload(state, info(), media));
    } catch {
      // The shell is gone (the activity is being destroyed); nothing to update.
    }
  };
  const playing = (): void => {
    send('playing');
  };
  const paused = (): void => {
    send(media.ended ? 'stopped' : 'paused');
  };
  const position = (): void => {
    send(media.paused ? 'paused' : 'playing');
  };
  const events: [string, () => void][] = [
    ['playing', playing],
    ['pause', paused],
    ['ended', paused],
    ['seeked', position],
    ['durationchange', position],
    ['ratechange', position],
  ];
  for (const [name, fn] of events) {
    media.addEventListener(name, fn);
  }
  window.__torrentPlayerMedia = (action, arg) => {
    runNativeAction(media, handlers, action, arg);
  };
  if (!media.paused) {
    playing();
  }
  return () => {
    for (const [name, fn] of events) {
      media.removeEventListener(name, fn);
    }
    if (window.__torrentPlayerMedia) {
      delete window.__torrentPlayerMedia;
    }
    send('stopped');
  };
}
