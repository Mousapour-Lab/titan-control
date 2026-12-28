# 18: حالت گیمینگ و بستن برنامه‌های مزاحم

Category: حالت گیمینگ
Type: task
Status: ready-for-agent
Blocked by: 04

## What to build

در حالت گیمینگ، فقط برنامه‌های مزاحمی که بی‌دلیل ترد و CPU مصرف می‌کنند بسته شوند؛ هر برنامه قابل روشن و خاموش کردن است.

## Requirements

- [ ] R1: لیست پیش‌فرض برنامه‌های مزاحم (مرورگر، OneDrive، Teams و همگام‌سازها) با وضعیت روشن/خاموش.
- [ ] R2: بسته شدن فقط وقتی مصرف CPU یا تعداد ترد از آستانه بالاتر باشد.
- [ ] R3: قبل از بستن، فهرست و دلیل نمایش داده شود، مگر کاربر بسته شدن خودکار را فعال کرده باشد.
- [ ] R4: محافظت: پروسه‌های سیستمی ویندوز، برنامه‌های امنیتی و ضد-ویروس، خود TITAN Control، و برنامه‌های ارتباطی انتخاب‌شده هرگز بسته نشوند.
- [ ] R5: پایان حالت گیمینگ، برنامه‌های بسته‌شده فهرست شوند ولی به‌طور خودکار دوباره باز نشوند.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد (خالص): فیلتر امن بستن؛ پروسه سیستمی، ضد-ویروس، خود برنامه و برنامه‌های ارتباطی هرگز انتخاب نشوند.
- تست واحد: تصمیم‌گیر آستانه ترد و CPU.
- تست واحد: حالت خودکار و دستی.
- تست واحد: تفکیک هر برنامه روشن/خاموش.

## Out of scope

- بستن پروسه‌های سیستمی یا امنیتی.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
