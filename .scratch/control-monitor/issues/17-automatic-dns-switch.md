# 17: تعویض خودکار DNS در بازی

Category: شبکه
Type: task
Status: ready-for-agent
Blocked by: 14, 15, 16

## What to build

در حین بازی، اگر پینگ یا جیتر یا پکت‌لاس بد شود، DNS بهتر از فهرست تیکت ۱۴ بدون اطلاع‌رسانی به کاربر تعویض شود و هر تعویض ثبت شود.

## Requirements

- [ ] R1: پایش دوره‌ای پینگ به گوگل و نقاط یوبی‌سافت با روش تیکت ۱۶.
- [ ] R2: تصمیم تعویض با آستانه و هیسترزیس (جلوگیری از تعویض پی‌درپی).
- [ ] R3: تغییر DNS آداپتور فعال با دسترسی ادمین و بازگشت در پایان بازی یا خطا.
- [ ] R4: هر تعویض در لاگ ثبت شود (زمان، DNS قبلی، DNS جدید، دلیل).
- [ ] R5: کاربر می‌تواند این ویژگی را خاموش کند.

## TDD plan (write these tests first, see them fail, then implement)

- تست واحد (خالص): تصمیم‌گیر تعویض با دنباله پینگ و هیسترزیس.
- تست واحد: انتخاب بهترین DNS از فهرست با حذف DNS فعلی.
- تست واحد: بازگشت به DNS اصلی در خاتمه بازی.

## Out of scope

- ساخت DNS سفارشی جدید.

## Agent loop protocol

- Work on this ticket only. Do not stop until every requirement and TDD test above is done and the CI workflow (`.github/workflows/windows-ci.yml`) is green on the pushed branch.
- Cycle: write failing test → push → read CI log → implement → push → repeat until green.
- Do not modify docs/PRODUCT_SPEC.md or other tickets' files. Do not change the branch name; push only to arena/8816d5e4-titan-control.
- Final report: list requirements done (R-numbers), tests added, CI run URL and conclusion, and anything that remains open. Mark Status: resolved only when CI is green.

## Progress

- بخش تصمیم خالص انجام شد و CI سبز است (`52333857638`): آستانه بد بودن لینک، حساسیت به ۳ نمونه پیاپی بد (هیسترزیس)، کول‌داون ۶۰ ثانیه، حداقل بهبود امتیاز، انتخاب بهترین DNS غیر فعلی، بازگشت به DNS اصلی بعد از بازی. فایل: `apps/titan-desktop/src/dns_switch.rs`.
- باقی‌مانده: اعمال تغییر DNS روی ویندوز (netsh یا WMI، نیازمند ادمین)، اتصال به حلقه نمونه‌گیری حین بازی، و رابط خاموش/روشن. اعمال تغییر تنظیمات شبکه منوط به تأیید مالک است.
- تا این بخش‌ها تمام نشوند، وضعیت `ready-for-agent` می‌ماند.
