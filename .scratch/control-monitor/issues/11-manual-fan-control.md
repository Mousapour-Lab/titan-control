# 11: کنترل دستی فن

Category: کنترل سخت‌افزار
Type: task
Status: ready-for-agent
Blocked by: 10

## What to build

کاربر سرعت هر فن غیرمحافظت‌شده را دستی تنظیم کند و تغییرات ثبت شود.

## Requirements

- [ ] R1: تنظیم سرعت فقط برای فن‌های غیرمحافظت‌شده.
- [ ] R2: حداقل و حداکثر سرعت امن برای هر فن.
- [ ] R3: تغییر ناموفق، به وضعیت قبلی برگردد و خطا نشان داده شود.
- [ ] R4: هر تغییر در لاگ ثبت شود.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: رد درخواست برای فن محافظت‌شده.
- تست واحد: محدودیت حداقل و حداکثر.
- تست واحد: بازگشت به مقدار قبلی در خطا.

## Out of scope

- سیاست خودکار (تیکت ۱۲).

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
