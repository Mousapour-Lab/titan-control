# 01: بازنویسی محدوده محصول و ADR

Category: مستندات
Type: task
Status: resolved
Blocked by: None (can start immediately)

## What to build

README و ARCHITECTURE باید با مشخصات محصول هم‌خوان شوند و ADR جدید برای تغییر جهت ثبت شود.

## Requirements

- [x] R1: README بخش Scope boundaries را بازنویسی کند: دیگر read-only نیست؛ کنترل فن/RGB، لانچر، اورلی، DNS و حالت گیمینگ را شامل شود.
- [x] R2: ADR جدید در docs/ADR با شماره بعدی بسازد: تغییر جهت از read-only به کنترل و تحلیل، با دلیل و پیامدها.
- [x] R3: docs/ARCHITECTURE.md را به‌روز کند: ماژول‌های جدید (launcher، network، fan، rgb، overlay، gaming) را به‌صورت طرح بدون پیاده‌سازی بیان کند.
- [x] R4: ADR-0002 را با ارجاع به ADR جدید علامت‌گذاری کند (بدون حذف).

## TDD plan (write these tests first, see them fail, then implement)

- بررسی دستی: هیچ جمله‌ای در README نباشد که ادعا کند برنامه read-only یا بدون ادمین است.
- CI (cargo fmt/check) بدون تغییر کد سبز بماند.

## Out of scope

- پیاده‌سازی کد.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Resolution

- Branch: arena/8816d5e4-titan-control. CI (Windows x64) green on the commit that closed this ticket.
