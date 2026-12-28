# 15: مانیتور ترافیک برنامه‌ها در بازی

Category: شبکه
Type: task
Status: ready-for-agent
Blocked by: 04

## What to build

در حین بازی، برنامه‌هایی که ترافیک دارند نمایش داده شوند؛ کاربر می‌تواند برنامه‌هایی مثل Discord، TeamSpeak و خود بازی را نادیده بگیرد.

## Requirements

- [ ] R1: فهرست برنامه‌های دارای اتصال فعال با میزان ترافیک (تقریبی).
- [ ] R2: تیک «نادیده گرفتن» برای هر برنامه؛ ذخیره در تنظیمات.
- [ ] R3: خود بازی به‌صورت پیش‌فرض نادیده گرفته شود.
- [ ] R4: فقط در زمان بازی فعال باشد.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: فیلتر نادیده‌گرفتن برنامه‌ها و خود بازی.
- تست واحد: تبدیل نمونه‌های ترافیک به فهرست مرتب.

## Out of scope

- تغییر DNS (تیکت ۱۷).

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
