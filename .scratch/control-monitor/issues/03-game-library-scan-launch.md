# 03: اسکن و اجرای بازی‌ها

Category: لانچر بازی
Type: task
Status: in-progress
Blocked by: None (can start immediately)

## What to build

برنامه بازی‌های نصب‌شده را پیدا می‌کند، فهرست را نشان می‌دهد و از همان صفحه بازی را اجرا می‌کند.

## Requirements

- [ ] R1: منابع اسکن: کتابخانه‌های استیم (libraryfolders.vdf و appmanifest_*.acf)، ثبت‌نام Uninstall ویندوز، منوی Start، و پوشه‌های انتخابی کاربر.
- [ ] R2: بازی استیم با steam://rungameid/<appid> اجرا شود.
- [ ] R3: بازی exe مستقل مستقیم اجرا شود (با پوشه کاری صحیح).
- [ ] R4: فهرست بازی‌ها بدون تکرار باشد (کلید: appid یا مسیر exe نرمال‌شده).
- [ ] R5: صفحه Gaming (Page::Gaming) از placeholder خارج شود و فهرست واقعی را نشان دهد.
- [ ] R6: نتیجه اسکن در حافظه کش شود و هر بار کامل اسکن نشود.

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

## Implementation notes (branch arena/3992ef6d-titan-control)

- Worked on branch `arena/3992ef6d-titan-control` (the branch this session is bound to); this scratch copy tracks the ticket here.
