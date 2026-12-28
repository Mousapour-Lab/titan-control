# 04: ثبت زمان بازی و نشست‌ها

Category: تحلیل بازی
Type: task
Status: ready-for-agent
Blocked by: 03

## What to build

وقتی بازی‌ای که از لانچر اجرا شده یا پروسه‌اش شناخته شده در حال اجراست، زمان شروع و پایان ثبت شود و در UI دیده شود.

## Requirements

- [ ] R1: تشخیص بازی در حال اجرا از روی پروسه‌ها (نام exe یا مسیر، مرتبط با فهرست تیکت ۰۳).
- [ ] R2: هر نشست: بازی، شروع، پایان، مدت. ذخیره محلی در فایل JSON یا فشرده در پوشه داده برنامه.
- [ ] R3: نشست نیمه‌کاره (کرش برنامه) در راه‌اندازی بعدی بسته شود.
- [ ] R4: نمایش مجموع زمان هر بازی و آخرین نشست در صفحه Gaming.
- [ ] R5: حالت Gaming در scheduler فعال شود وقتی بازی در حال اجراست.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: ماشین حالت نشست (شروع، ادامه، پایان، کرش) با ساعت تزریقی.
- تست واحد: جمع زمان و ترتیب نشست‌ها.
- تست واحد: بازیابی نشست نیمه‌کاره.
- تست واحد: تبدیل پروسه‌های فهرست‌شده به بازی شناخته‌شده (تابع خالص).

## Out of scope

- FPS یا اورلی.
- تحلیل عمیق عملکرد.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
