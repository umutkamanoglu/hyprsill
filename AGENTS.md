# Hyprsill working agreement

- Ask the user when a new product or architectural decision is uncertain.
- Do not run tests, benchmarks, or Hyprsill itself until the user explicitly asks.
- `cargo check` and `cargo build` are allowed. Do not add automatic test CI.
- Keep Explorer running and never change the system shell configuration in this phase.
- Use Rust and native Windows APIs; keep unsafe code within platform/render boundaries.
- Support Windows 10 1507+ and Windows 11 x64. Probe newer APIs dynamically.
- Blur is limited to Hyprsill surfaces, with a solid fallback when unsupported.
- Commit each meaningful completed update with a detailed message, then push normally
  to the repository's default branch. Do not force push.
- Report compile verification separately from runtime behavior, which is unverified
  until the user authorizes running the application.
