# 12: سیاست خودکار فن (آستانه، تایمر بیکاری، هیسترزیس)

Category: کنترل سخت‌افزار
Type: task
Status: ready-for-agent
Blocked by: 11

## What to build

فن‌های اضافی کیس در شرایط خنک یا بیکاری خاموش شوند؛ با دما یا بار بالا دوباره روشن شوند. فن‌های محافظت‌شده هرگز خاموش نمی‌شوند.

## Requirements

- [ ] R1: آستانه دمای روشن و خاموش شدن با هیسترزیس (مثلاً خاموش زیر ۴۵ و روشن بالای ۵۲ درجه).
- [ ] R2: تایمر بیکاری قبل از خاموش شدن.
- [ ] R3: فن محافظت‌شده هرگز به صفر نرسد، حتی اگر سیاست بگوید.
- [ ] R4: کاربر می‌تواند سیاست را غیرفعال کند.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد (خالص): ماشین حالت فن با دنباله دمای نمونه: خاموش، روشن، بدون نوسان در ناحیه هیسترزیس.
- تست واحد: تایمر بیکاری با ساعت تزریقی.
- تست واحد: فن محافظت‌شده هرگز خاموش نشود (ویژگی/property test).
- تست واحد: دانلود طولانی (بار بالا) فن را روشن نگه دارد.

## Out of scope

- تنظیم منحنی پیچیده.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
