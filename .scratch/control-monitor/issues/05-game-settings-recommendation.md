# 05: تنظیمات پیشنهادی بازی بر اساس سخت‌افزار

Category: تحلیل بازی
Type: task
Status: ready-for-agent
Blocked by: 03

## What to build

برای بازی‌های استیم، نیازمندی‌های رسمی از Steam Store API گرفته شود و با سخت‌افزار شناسایی‌شده مقایسه شود. نتیجه به‌صورت پیشنهاد (نه قطعی) نمایش داده شود.

## Requirements

- [ ] R1: دریافت pc_requirements از Steam Store API با کش محلی و timeout کوتاه؛ بدون اینترنت، برنامه کرش نکند.
- [ ] R2: پارس نیازمندی‌های حداقل و توصیه‌شده (CPU، RAM، GPU، VRAM، ذخیره‌سازی).
- [ ] R3: تطبیق با سخت‌افزار شناسایی‌شده (CPU، RAM، GPU) و خروجی سه سطح: احتمالاً روان، احتمالاً ناروان، نامشخص.
- [ ] R4: بازی‌های exe مستقل: ورود دستی مشخصات توسط کاربر ذخیره شود.
- [ ] R5: برچسب UI باید «پیشنهاد» باشد، نه قطعی.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: پارس پاسخ نمونه (فیکسچر JSON) به نیازمندی‌ها.
- تست واحد: تابع تطبیق با جدول مرزی (کمتر، برابر، بیشتر از حداقل و توصیه‌شده).
- تست واحد: رفتار بدون شبکه (کش یا نامشخص).

## Out of scope

- منابع غیررسمی و اسکرپ سایت‌ها.
- بروزرسانی خودکار هر روز.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
