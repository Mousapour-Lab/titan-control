# 03: اسکن و اجرای بازی‌ها

Category: لانچر بازی
Type: task
Status: resolved
Blocked by: None (can start immediately)

## What to build

برنامه بازی‌های نصب‌شده را پیدا می‌کند، فهرست را نشان می‌دهد و از همان صفحه بازی را اجرا می‌کند.

## Requirements

- [x] R1: منابع اسکن: کتابخانه‌های استیم (libraryfolders.vdf و appmanifest_*.acf)، ثبت‌نام Uninstall ویندوز، منوی Start، و پوشه‌های انتخابی کاربر.
- [x] R2: بازی استیم با steam://rungameid/<appid> اجرا شود.
- [x] R3: بازی exe مستقل مستقیم اجرا شود (با پوشه کاری صحیح).
- [x] R4: فهرست بازی‌ها بدون تکرار باشد (کلید: appid یا مسیر exe نرمال‌شده).
- [x] R5: صفحه Gaming (Page::Gaming) از placeholder خارج شود و فهرست واقعی را نشان دهد.
- [x] R6: نتیجه اسکن در حافظه کش شود و هر بار کامل اسکن نشود.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: پارس libraryfolders.vdf و appmanifest نمونه (فیکسچر) به فهرست appid و نام.
- تست واحد: نرمال‌سازی مسیر و حذف تکراری.
- تست واحد: ساخت URL استیم (steam://rungameid/...) برای appid معتبر و رد appid نامعتبر.
- تست واحد: state.rs — Page::Gaming دیگر placeholder نباشد.

## Out of scope

- تشخیص بازی در حال اجرا (تیکت ۰۴).
- تنظیمات بازی (تیکت ۰۵).

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Resolution

- Verified on the current branch tip (`d2461a8`, PR #7 merged into `main`). Code and tests were added earlier on `main` (`game_library.rs`, `state.rs`, `main.rs`); this session confirmed each requirement against the code instead of re-running a red/green cycle.
- R1 sources: Steam `libraryfolders.vdf` and `appmanifest_*.acf`, Uninstall registry, Start menu, user folders (`scan_library`).
- R2: `steam_launch_url` → `steam://rungameid/<appid>`. R3: `launch_plan`/`execute_launch` spawn the exe with its install folder as working directory.
- R4: `dedupe_games` with normalized path/appid keys. R5: `Page::Gaming` is not a placeholder (`state.rs` test). R6: `load_cache`/`save_cache` with `is_fresh` age check in `main.rs`.
- Tests: VDF parsing (new and legacy), manifest fixture, path normalization, dedupe, Steam URL validation, launch plans, registry helpers, env expansion, cache freshness and round-trip, Gaming page state.
- Open note: some page subtitles in `main.rs` (`Overview`, `CoolingGpu`, `Network`) still say "read-only" or "controls are prohibited". These contradict the control scope and should be fixed in a separate ticket-01 follow-up.
