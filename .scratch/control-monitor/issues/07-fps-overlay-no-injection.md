# 07: اورلی FPS بدون تزریق

Category: اورلی
Type: task
Status: ready-for-agent
Blocked by: 04, 06

## What to build

برای بازی‌های ضد-تقلب، FPS و فریم‌تایم از ETW خوانده شود و روی پنجره شفاف بالای بازی نمایش داده شود.

## Requirements

- [ ] R1: خواندن FPS و فریم‌تایم از ETW (روش PresentMon) بدون تزریق کد.
- [ ] R2: پنجره شفاف topmost، click-through، بدون گرفتن فوکوس.
- [ ] R3: نمایش FPS، فریم‌تایم و مصرف CPU/GPU/RAM/VRAM و دما.
- [ ] R4: تشخیص ضد-تقلب از فهرست تیکت ۰۶؛ اگر نامشخص باشد، بدون تزریق.
- [ ] R5: موقعیت و نمایش در تنظیمات قابل تغییر باشد.
- [ ] R6: تم‌ها (ViceCity، Cyberpunk، Tactical) روی اورلی اعمال شوند.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: محاسبه میانگین، کمینه و فریم‌تایم از دنباله نمونه (تابع خالص).
- تست واحد: تصمیم‌گیر تزریق/بدون تزریق بر اساس فهرست ضد-تقلب و حالت نامشخص.
- تست واحد: تبدیل رویدادهای Present به FPS با پنجره زمانی.

## Out of scope

- تزریق کد.
- ضبط ویدیو.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Progress

- بخش خالص انجام شد و CI سبز است (`52323248680`): محاسبه FPS و 1% low از frame time، و سیاست انتخاب حالت اوверلی (غیرفعال، ETW پنجره‌ای، تزریق) در `apps/titan-desktop/src/overlay.rs`.
- باقی‌مانده: ثبت ETW، پنجره شفاف topmost، نمایش مصرف CPU/GPU/RAM/VRAM، و اتصال به صفحه بازی. این‌ها Windows-only هستند و روی ماشین هدف تست می‌شوند.
- تا این بخش‌ها تمام نشوند، وضعیت تیکت `ready-for-agent` می‌ماند.
