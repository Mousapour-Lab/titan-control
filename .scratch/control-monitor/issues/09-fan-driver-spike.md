# 09: اسپایک درایور فن و RGB

Category: کنترل سخت‌افزار
Type: research
Status: ready-for-human
Blocked by: None (can start immediately)

## What to build

انتخاب مسیر سطح پایین برای فن و RGB، بررسی امضا و لیست مسدودسازی ویندوز، و تست روی یک مادربرد.

## Requirements

- [ ] R1: مقایسه WinRing0 و جایگزین‌ها: پشتیبانی مادربرد، امضا، مسدودسازی، مجوز.
- [ ] R2: تست روی حداقل دو مادربرد (یا یک مادربرد و یک نمونه دیگر).
- [ ] R3: خروجی: تصمیم ADR و جدول دسترسی به SMBus/ISA و کنترلرهای فن.
- [ ] R4: ریسک امنیتی و تعهد کاربر برای نصب.

## TDD plan (write these tests first, see them fail, then implement)

- تحقیق با خروجی ADR جدید و فیکسچر خواندن نمونه (بدون نوشتن).

## Out of scope

- نوشتن روی فن یا RGB در این تیکت.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
