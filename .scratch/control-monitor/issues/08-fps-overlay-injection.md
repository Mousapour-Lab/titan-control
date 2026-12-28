# 08: اورلی FPS با تزریق (بازی‌های بدون ضد-تقلب)

Category: اورلی
Type: task
Status: ready-for-agent
Blocked by: 07

## What to build

برای بازی‌های بدون ضد-تقلب و غیر استیم/اپیک، اورلی با تزریق مثل Afterburner، با طراحی جذاب‌تر.

## Requirements

- [ ] R1: تزریق فقط وقتی انجام شود که ضد-تقلب تشخیص داده نشود و بازی در فهرست مجاز باشد.
- [ ] R2: کاربر باید تزریق را برای هر بازی صریحاً فعال کرده باشد.
- [ ] R3: داده‌های اورلی همان مدل تیکت ۰۷ را مصرف کنند.
- [ ] R4: در صورت خطا در تزریق، بازی و برنامه کرش نکنند.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد: تصمیم‌گیر «مجاز به تزریق» (ضد-تقلب، تأیید کاربر، فهرست).
- تست واحد: مدل داده مشترک اورلی.

## Out of scope

- تزریق به بازی‌های ضد-تقلب.
- پشتیبانی Vulkan اگر لازم نباشد.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.
