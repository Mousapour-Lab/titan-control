# 16: تحقیق: روش سنجش پینگ به گوگل و یوبی‌سافت

Category: تحقیق
Type: research
Status: resolved
Blocked by: None (can start immediately)

## What to build

روش دقیق سنجش پینگ مشخص شود؛ ICMP احتمالاً به سرورهای یوبی‌سافت بلاک است، پس پورت یا TCP/UDP و لیست نقاط سنجش انتخاب شود.

## Requirements

- [ ] R1: بررسی ICMP، TCP و UDP برای گوگل و نقاط یوبی‌سافت اروپا (R6 Siege).
- [ ] R2: روش انتخاب سرور یا نقطه سنجش، و آیا لیست عمومی وجود دارد.
- [ ] R3: خروجی: ADR یا جدول روش سنجش برای تیکت ۱۷.

## TDD plan (write these tests first, see them fail, then implement)

- خروجی در docs/ یا ADR قرار گیرد و تیکت ۱۷ از آن استفاده کند.

## Out of scope

- پیاده‌سازی.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Resolution

- سیاست و روش در docs/research تأیید شد (۲۰۲۶-۱۲-۲۸).
