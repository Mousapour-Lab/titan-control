# 14: بنچمارک DNS و فهرست رتبه‌بندی‌شده

Category: شبکه
Type: task
Status: resolved
Blocked by: None (can start immediately)

## What to build

در شروع کار همه DNSهای موجود بنچ شوند؛ معیار: پینگ، جیتر و پکت‌لاس. فهرست پذیرفته‌شده رتبه‌بندی و ذخیره شود.

## Requirements

- [x] R1: فهرست DNSهای عمومی پیش‌فرض و DNS فعلی سیستم.
- [x] R2: بنچ هر DNS با چند نمونه پرس‌وجو: میانگین پینگ، جیتر (انحراف معیار) و نرخ از دست رفتن.
- [x] R3: امتیازدهی وزن‌دار و رد DNSهایی که از آستانه می‌گذرند.
- [x] R4: نتیجه در فایل محلی ذخیره شود و بنچ کامل در پس‌زمینه با اولویت پایین اجرا شود.
- [x] R5: کاربر بتواند بنچ را دستی دوباره اجرا کند.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد (خالص): محاسبه جیتر و پکت‌لاس از دنباله نمونه‌ها.
- تست واحد (خالص): امتیازدهی و رتبه‌بندی با جدول نمونه.
- تست واحد: رد DNS وقتی پکت‌لاس از آستانه بیشتر است.
- تست واحد: حالت بدون شبکه بدون کرش.

## Out of scope

- تعویض DNS (تیکت ۱۷).

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Resolution

- Branch: arena/8816d5e4-titan-control. CI (Windows x64) green on the commit that closed this ticket.
- Runtime wiring (in-game DNS switching) belongs to ticket 17.
