# ADR 0002: Stop at the shell before hardware telemetry

- Status: accepted for the first checkpoint.
- Date: 2026-12-25

## Context

The project specification explicitly limits the first task to Milestone 0 and the smallest Milestone 1 foundation, and asks the agent to stop and report before starting hardware telemetry. This environment is Linux aarch64 and does not have the target Windows/MSVC build tools or access to the specified PC.

## Decision

Implement workspace/bootstrap, typed navigation events/state, structured logging, safe per-user configuration, a minimal Slint shell, and unit tests only. Do not add Windows sensor APIs, vendor libraries, mock production readings, periodic sampling, SQLite, or system controls in this checkpoint.

## Consequences

The main screen reports that no provider is connected and shows no invented values. Hardware provider interfaces and verified values are next work only after the shell/build checkpoint is reviewed and the actual Windows machine can be used for validation.
