import { describe, expect, it, vi } from 'vitest';
import { nativeStatePayload, runNativeAction } from './nativeMedia';

const info = { title: 'Track 1', subtitle: 'Album', hasNext: true };

function payload(currentTime: number, duration: number): Record<string, unknown> {
  return JSON.parse(
    nativeStatePayload('playing', info, { currentTime, duration, playbackRate: 1 }),
  ) as Record<string, unknown>;
}

describe('nativeStatePayload', () => {
  it('reports times in milliseconds', () => {
    expect(payload(12.3456, 180)).toEqual({
      state: 'playing',
      title: 'Track 1',
      subtitle: 'Album',
      hasNext: true,
      positionMs: 12346,
      durationMs: 180000,
      rate: 1,
    });
  });

  it('marks an unknown duration as -1', () => {
    const json = payload(0, NaN);
    expect(json.durationMs).toBe(-1);
    expect(json.positionMs).toBe(0);
  });
});

describe('runNativeAction', () => {
  function media(): { el: HTMLMediaElement; play: () => Promise<void>; pause: () => void } {
    const play = vi.fn(() => Promise.resolve());
    const pause = vi.fn();
    const el = { currentTime: 50, play, pause } as unknown as HTMLMediaElement;
    return { el, play, pause };
  }

  it('plays and pauses', () => {
    const { el, play, pause } = media();
    runNativeAction(el, {}, 'play');
    runNativeAction(el, {}, 'pause');
    expect(play).toHaveBeenCalledOnce();
    expect(pause).toHaveBeenCalledOnce();
  });

  it('seeks in milliseconds and restarts on previous', () => {
    const { el } = media();
    runNativeAction(el, {}, 'seekTo', 90_500);
    expect(el.currentTime).toBe(90.5);
    runNativeAction(el, {}, 'previous');
    expect(el.currentTime).toBe(0);
  });

  it('plays the next item through the handler', () => {
    const next = vi.fn();
    runNativeAction(media().el, { next }, 'next');
    expect(next).toHaveBeenCalledOnce();
  });

  it('ignores unknown actions and bad seek targets', () => {
    const { el } = media();
    runNativeAction(el, {}, 'seekTo', NaN);
    runNativeAction(el, {}, 'rewind');
    expect(el.currentTime).toBe(50);
  });
});
