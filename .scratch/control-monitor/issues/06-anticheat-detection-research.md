# 06: تحقیق: شناسایی ضد-تقلب‌ها

Category: تحقیق
Type: research
Status: resolved
Blocked by: None (can start immediately)

## What to build

فهرست ضد-تقلب‌های رایج (EasyAntiCheat، BattlEye، Vanguard، یوبی‌سافت و غیره)، فایل‌ها و سرویس‌های شاخص و قاعده تشخیص را مشخص کند.

## Requirements

- [ ] R1: فهرست ضد-تقلب‌ها با نام سرویس، نام فایل، و پوشه‌های معمول.
- [ ] R2: قاعده تشخیص قطعی یا حدسی برای هر بازی و سیاست در حالت نامشخص.
- [ ] R3: خروجی به‌صورت فیکسچر یا جدول داده برای تست‌های تیکت ۰۷ و ۰۸.
- [ ] R4: ریسک‌های حقوقی و ضد-تقلب تزریق کد هر روش.

## TDD plan (write these tests first, see them fail, then implement)

- خروجی این تحقیق به‌صورت جدول در docs/ قرار گیرد و تیکت‌های ۰۷ و ۰۸ از آن استفاده کنند.

## Out of scope

- پیاده‌سازی.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Resolution

- سیاست و روش در docs/research تأیید شد (۲۰۲۶-۱۲-۲۸).
