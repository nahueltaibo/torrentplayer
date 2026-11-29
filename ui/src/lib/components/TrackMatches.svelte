<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<script lang="ts">
  /*
   * Songs found inside the top results of a music search: each matching audio file, with the
   * album or discography it is in, to play or queue on its own.
   */
  import type { SearchResultDto, TrackMatchDto } from '../ipc';
  import { formatBytes } from '../format';
  import { trackName } from '../search';

  interface Props {
    matches: readonly TrackMatchDto[];
    /** The search's results, to name and add the torrent each song is in. */
    results: readonly SearchResultDto[];
    /** Still reading torrents. */
    looking: boolean;
    isTorrentBusy: (source: string, infoHash?: string | null) => boolean;
    onPlay?: ((result: SearchResultDto, match: TrackMatchDto) => void) | undefined;
    onQueue?: ((result: SearchResultDto, match: TrackMatchDto) => void) | undefined;
  }

  let { matches, results, looking, isTorrentBusy, onPlay, onQueue }: Props = $props();

  const rows = $derived(
    matches.flatMap((match) => {
      const result = results.find((r) => r.key === match.key);
      return result ? [{ match, result }] : [];
    }),
  );
</script>

{#if rows.length > 0 || looking}
  <section class="songs" aria-label="Songs">
    <h2>
      Songs
      {#if looking}<span class="looking" aria-live="polite">looking inside albums…</span>{/if}
    </h2>
    {#if rows.length > 0}
      <ul>
        {#each rows as { match, result } (`${match.key}:${String(match.index)}`)}
          <li>
            <div class="text">
              <span class="name">{trackName(match.path)}</span>
              <span class="from">{result.title} · {formatBytes(match.length)}</span>
            </div>
            <div class="actions">
              {#if onPlay}
                <button
                  type="button"
                  disabled={isTorrentBusy(result.link, match.infoHash)}
                  title="Add the album and play this song now"
                  onclick={() => {
                    onPlay(result, match);
                  }}>{isTorrentBusy(result.link, match.infoHash) ? 'Loading…' : 'Play'}</button
                >
              {/if}
              {#if onQueue}
                <button
                  type="button"
                  class="secondary"
                  title="Add this song to the queue"
                  onclick={() => {
                    onQueue(result, match);
                  }}>Queue</button
                >
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  .songs {
    width: 100%;
    min-width: 0;
    text-align: start;
  }

  h2 {
    margin: 0 0 0.5rem;
    font-size: 1rem;
    font-weight: 600;
  }

  .looking {
    margin-left: 0.5rem;
    color: var(--text-muted);
    font-size: 0.85rem;
    font-weight: 400;
  }

  ul {
    display: grid;
    gap: 0.35rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }

  li {
    display: flex;
    align-items: center;
    gap: 0.75rem;
    padding: 0.5rem 0.75rem;
    border-radius: 0.5rem;
    background: var(--surface);
  }

  .text {
    display: grid;
    flex: 1;
    min-width: 0;
  }

  .name {
    overflow: hidden;
    color: var(--text);
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .from {
    overflow: hidden;
    color: var(--text-muted);
    font-size: 0.85rem;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .actions {
    display: flex;
    flex: none;
    gap: 0.4rem;
  }

  button {
    padding: 0.4rem 0.9rem;
    border: none;
    border-radius: 0.5rem;
    background: var(--accent);
    color: #1a1408;
    font: inherit;
    font-weight: 600;
    white-space: nowrap;
    cursor: pointer;
  }

  button:disabled {
    opacity: 0.45;
    cursor: default;
  }

  button.secondary {
    border: 1px solid #3a3731;
    background: transparent;
    color: var(--text);
    font-weight: 500;
  }

  @media (pointer: coarse) {
    button {
      min-height: 2.75rem;
    }
  }
</style>
