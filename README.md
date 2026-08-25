# tokenmon-rs

Rust port of [token-monitor](https://github.com/Javis603/token-monitor): read
each host's AI-tool token usage via
[tokscale-core](https://github.com/Javis603/tokscale), write one JSON record
per host, aggregate a shared directory, and show a multi-host TUI.

Status: **M5 (multi-host verification)** — see [PLAN.md](PLAN.md) for the milestone plan.

## Usage

```text
tokenmon collect --once [--clients a,b] [--since YYYY-MM-DD]
tokenmon tui [--interval SECS]   # q quit · r refresh · tab view · 1/2/3 period
```

`collect --once` writes `devices/<deviceId>.json` under `%APPDATA%\tokenmon\`
(Windows) or `~/.config/tokenmon/` (elsewhere); the TUI reuses the same
collection path, rewrites the file on every tick, and aggregates every device
file in the folder into a fleet view. `Tab` cycles hosts / by-client /
by-model; `1`/`2`/`3` switch the today/month/allTime window. Hosts whose
today window has ended are excluded from the fleet totals and rendered
grayed out.

Environment:

- `TOKENMON_ALL_TIME_SINCE` — all-time window epoch (default `2024-01-01`)
- `TOKENMON_DATA_DIR` — override the devices directory (tests / shared folders)
- `TOKENMON_NETDISK_DIR` — optional netdisk mirror directory (M4)

## Netdisk mirroring

When `TOKENMON_NETDISK_DIR` points at a synced folder (Baidu Sync, OneDrive,
…), every collection tick also writes `<deviceId>.json` there — the same
filename and content as the local copy — so another host can aggregate it from
the shared folder. Both `collect --once` and the TUI do this after the local
write succeeds.

The mirror write is throttled: it is skipped when the content is unchanged and
the last mirror write was under 5 minutes ago, so the file doubles as a
liveness heartbeat without hammering the sync client on every 60s tick. The
mirror file is written atomically (`tmp` + rename) with 3 retries for transient
lockups by the sync client. A mirror failure only logs a warning — the local
record is already written and stays authoritative.

Without `TOKENMON_NETDISK_DIR` set, no mirror directory is created and no
extra writes happen.

## Multi-host deployment

One shared netdisk folder + one `tokenmon` per machine is the whole setup:

1. On every machine, set `TOKENMON_NETDISK_DIR` to the same synced folder
   (e.g. `D:\BaiduSync\devices` on each host).
2. Run `tokenmon tui` (or schedule `tokenmon collect --once`).

The TUI aggregates the local devices folder **and** the shared netdisk folder:
its own record plus every other host's mirrored file. Each host appears as one
row (newest `updatedAt` wins if a host is reachable through both paths), and
its today/month windows count into the fleet totals only while they are open.
The host table sorts by usage and shows a share bar, so the busiest machine is
on top.

Freshness is shown per host as "X s/m/h/d ago" from that host's `updatedAt`.
A host whose last write is old (machine off, netdisk not syncing) still keeps
its allTime contribution — only its expired today/month windows drop out —
and its row renders grayed. A brand-new `tui` on the receiving side picks up
another host's row on the next 60s scan, once the sync client has delivered
the file.

### Clients that need a manual sync

Cursor and Antigravity only publish usable data after a sync step, and v1 does
not trigger it automatically. If you track those clients, run the sync yourself
(periodically, or before checking the TUI):

```text
tokscale sync              # Cursor
tokscale antigravity sync  # Antigravity
```

Until the first sync succeeds, those clients read as 0 — that is expected, not
a collection bug.

## Semantics notes

- Token totals come from tokscale-core's authoritative `DailyTotals.tokens`,
  which includes reasoning tokens. The `input`/`output`/`cacheRead`/
  `cacheWrite` components are informational and do not sum to `totalTokens`
  on clients that report reasoning as a disjoint bucket.
- M1 reconciliation: `collect --once` totals match
  `tokscale --json --today/--month/--since` exactly (verified back-to-back).
