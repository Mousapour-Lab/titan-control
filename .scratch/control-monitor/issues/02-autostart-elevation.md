# 02: اجرای همراه ویندوز با دسترسی ادمین

Category: سیستم/راه‌اندازی
Type: task
Status: resolved
Blocked by: None (can start immediately)

## What to build

کاربر برنامه را روشن می‌کند؛ برنامه با ویندوز بالا می‌آید، با دسترسی ادمین اجرا می‌شود و کاربر می‌تواند این گزینه را خاموش کند.

## Requirements

- [x] R1: build.rs مانیفست Windows با requestedExecutionLevel = requireAdministrator بدهد.
- [x] R2: تنظیم launch_at_startup (config.rs) واقعاً کلید Run در HKCU یا Task Scheduler با اجرای ادمین را بسازد و حذف کند.
- [x] R3: خاموش کردن تنظیم، ورودی ثبت‌شده را پاک کند.
- [x] R4: مسیر اجرایی ثبت‌شده همیشه مسیر فعلی exe باشد؛ اگر تغییر کرد، دوباره ثبت شود.
- [x] R5: اگر ثبت ناموفق بود، برنامه کرش نکند و خطا در لاگ و UI نشان داده شود.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: ساخت فرمان ثبت از مسیر exe (تابع خالص) و escape مسیرهای دارای فاصله.
- تست واحد: تصمیم‌گیر «باید ثبت شود / حذف شود / بدون تغییر» بر اساس تنظیم و وضعیت فعلی.
- تست‌های Windows-only با cfg(windows) برای نوشتن واقعی رجیستری (در CI اجرا شود).

## Out of scope

- اجرای واقعی با ادمین کردن کاربر (توسط تیکت خودکار نیست؛ ثبت دستی در ویندوز).

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Resolution

- Branch: arena/8816d5e4-titan-control. CI (Windows x64) green on the commit that closed this ticket.
- Manual check still needed on a real Windows 11 target: task `TITAN Control` runs elevated after reboot, and turning the setting off removes it.
- The UI toggle is not wired; the setting applies at the next launch.
