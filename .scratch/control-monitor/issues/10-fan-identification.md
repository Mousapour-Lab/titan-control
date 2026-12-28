# 10: شناسایی و نمایش هر فن به‌صورت جدا

Category: کنترل سخت‌افزار
Type: task
Status: ready-for-agent
Blocked by: 09

## What to build

هر فن شناسایی شود، سرعت و دما نمایش داده شود، و فن‌های محافظت‌شده (سه فن کولر مایع CPU و فن GPU) با برچسب مشخص شوند.

## Requirements

- [ ] R1: فهرست فن‌ها با شناسه، نام، سرعت (RPM) و منبع داده.
- [ ] R2: فن‌های محافظت‌شده قابل شناسایی دستی یا خودکار باشند و برچسب «محافظت‌شده» بگیرند.
- [ ] R3: مقدار نامعتبر یا صفر به‌عنوان Unavailable نمایش داده شود، نه مقدار حدسی.
- [ ] R4: نمایش در صفحه Hardware.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: نگاشت خروجی سنسور به فن با برچسب محافظت‌شده.
- تست واحد: رد مقادیر نامعتبر (مثل صفر یا خارج از محدوده).

## Out of scope

- نوشتن سرعت فن (تیکت ۱۱).
- کنترل خودکار (تیکت ۱۲).

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
