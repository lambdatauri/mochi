# ADR 0028: One background budget for hashing and previews

Status: accepted. Amends the two-worker preview limit of plan §5.1.

## Context

The **Files read at once** setting (ADR 0022) bounded hash streams only. Preview generation always ran two LibRaw workers, so on a large import hashing ran up to 16 streams on the owner's 32-thread machine while thumbnails trailed far behind. Preview reads also ignored the per-volume limits, so on a spinning disk a hash stream and two preview reads could compete for the same drive.

The installed preview worker on 64 of the owner's RAWs (40 Sony ARW, 24 Canon CR2, all with embedded previews, files already in memory):

| Workers | Previews/s | Peak memory per worker |
|---|---|---|
| 1 | 4.4 | 145 MB |
| 2 | 7.8 | 145 MB |
| 4 | 13.7 | 145 MB |
| 8 | 22.7 | 145 MB |
| 16 | 29.3 | 145 MB |
| 24 | 29.1 | 145 MB |

## Decision

- The hash limiter becomes `WorkLimiter`, which grants permits for two kinds of work, hashing and previews, from one budget. The setting keeps its stored value and default (half the logical CPUs) and is shown as **Background work: Photos processed at once**.
- Preview generation and JPEG-to-WebP conversion take a preview permit for the volume they read. The per-volume limits (one reader on a spinning or unknown disk) apply to both kinds together.
- While one kind waits with nothing running, the other cannot take the last free slot, so neither starves the other. A one-slot budget is shared in turn.
- Preview permits are also capped at one per 512 MB of available memory, measured when the limits are applied. The cap is set well above the 145 MB measured, because a full half-size decode needs more.
- While an analysis or plugin request runs on the CPU backend, the budget shrinks to two slots, one for each kind. It returns as soon as the request ends. An idle loaded runtime does not shrink it.
- The preview job pool and the LibRaw process pool are sized for the largest budget a user can choose; the limiter decides how many run.

## Consequences

- On the owner's machine, the default budget of 16 lets previews run about 3.7 times faster than the old two workers when hashing is idle, and keeps at least one preview running while hashing is busy.
- Up to one idle LibRaw process per slot may stay alive after a burst of previews.
- The 512 MB memory figure is a conservative estimate, not a measured peak for full decodes. It should be measured on RAWs without embedded previews.
