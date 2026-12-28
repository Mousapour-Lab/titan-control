# 13: افکت‌های RGB/ARGB

Category: کنترل سخت‌افزار
Type: task
Status: ready-for-agent
Blocked by: 09

## What to build

افکت‌های آماده RGB/ARGB از همان مسیر فن کنترل شوند؛ افکت‌ها با دما یا بار تغییر کنند.

## Requirements

- [ ] R1: حداقل سه افکت: موج، تنفس، چرخه رنگ مرتبط با دما یا بار CPU.
- [ ] R2: انتخاب افکت و رنگ پایه در تنظیمات.
- [ ] R3: قطع افکت در خروج برنامه (رنگ پیش‌فرض یا خاموش).
- [ ] R4: هماهنگ با تم‌های برنامه.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: تولید فریم رنگ برای هر افکت در زمان t (تابع خالص).
- تست واحد: نگاشت دما/بار به رنگ با مرزها.
- تست واحد: رنگ‌ها در بازه ۰ تا ۲۵۵.

## Out of scope

- همگام‌سازی با نرم‌افزار دیگر مادربرد.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
