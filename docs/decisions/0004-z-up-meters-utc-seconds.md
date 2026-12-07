# 0004. Z-up, meters, UTC seconds

- Status: Accepted
- Date: 2026-12-06 (recorded; in force since the first version)

## Context

Construction data comes from IFC, Revit, Navisworks and survey tools, and schedules from P6 and
MS Project. Mixed conventions cause silent errors: a model lying on its side, a schedule shifted
by a time zone.

## Decision

The world is right-handed and Z-up (+X east, +Y north), in meters, as in IFC, Revit and
Navisworks. Time is a `Timestamp` in seconds since the Unix epoch, UTC, and an entity exists
during a half-open `Lifespan` `[start, end)`. The README's Conventions table lists the rest
(screen pixels, clip depth).

## Consequences

Importers convert at the boundary, and the core never guesses. Seconds keep timestamps well
inside JavaScript's safe-integer range. Showing local dates is the host's job.
