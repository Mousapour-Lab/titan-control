# تحقیق تیکت ۰۶: شناسایی ضد-تقلب‌ها و سیاست تزریق

وضعیت: پیش‌نویس تهیه‌شده توسط ایجنت. نیازمند تأیید مالک محصول.
تاریخ تحقیق: 2026-12-28. منابع عمومی و نسبتاً جدید هستند، ولی ضد-تقلب‌ها و نام سرویس‌ها تغییر می‌کنند؛ قبل از پیاده‌سازی باید روی ماشین هدف هم تأیید شوند.

## ۱. فهرست ضد-تقلب‌ها و نشانه‌های شناسایی

| سیستم | ناشر | درایور کرنل | زمان بارگذاری | نشانه‌های قابل شناسایی (فرایند/سرویس/فایل) | بازی‌های نمونه |
|---|---|---|---|---|---|
| BattlEye | BattlEye Innovations | بله: `BEDaisy.sys` | با اجرای بازی | `BEService.exe`، `BEDaisy.sys` | Rainbow Six Siege، PUBG، Escape from Tarkov، DayZ |
| Easy Anti-Cheat (EAC) | Epic Games | بله: `EasyAntiCheat.sys` | با اجرای بازی | `EasyAntiCheat.exe`، `EasyAntiCheat_EOS.exe` | Fortnite، Rust، Apex Legends، Dead by Daylight |
| Riot Vanguard | Riot Games | بله: `vgk.sys` | معمولاً هنگام بوت ویندوز (در بعضی سیستم‌ها بر اساس تقاضا) | `vgc.exe`، `vgtray.exe`، `vgk.sys` | Valorant، League of Legends |
| EA Javelin | Electronic Arts | بله | با اجرای بازی (Battlefield 6 با Boot Protection) | سرویس/فایل EA Javelin | Battlefield 6، Apex Legends (از ۲۰۲۶) |
| Anti-Cheat Expert (ACE) | Tencent | بله | با اجرای بازی | نام سرویس ACE در پوشه بازی | Delta Force، Arena Breakout: Infinite |
| Denuvo Anti-Cheat | Irdeto | بله | در حالت‌های رقابتی | نام فرایند Denuvo AC در پوشه بازی | ARC Raiders، THE FINALS |
| KSS | Krafton | بله (برچسب Steam) | نامشخص | نامشخص | PUBG |
| FACEIT Anti-Cheat | ESL FACEIT Group | بله | نامشخص | `faceit` در نام سرویس | Counter-Strike 2 (مسابقات FACEIT) |
| Ricochet | Activision | بله | با اجرای بازی | نامشخص | Call of Duty |
| VAC | Valve | خیر (حالت کاربر) | با Steam و بازی | ماژول VAC در Steam | Counter-Strike 2، Dota 2 |

منابع: [Saturn Spoofer (مقایسه ضد-تقلب‌ها)](https://saturnspoofer.com/blog/anti-cheat-comparison)، [chams.gg (مقایسه ۲۰۲۶)](https://chams.gg/forum/anti-cheat-comparison-2026)، [TraceX (جدول درایور و زمان بارگذاری)](https://tracexhwidspoofer.com/blog/what-is-kernel-level-anti-cheat)، [chams.gg (نحوه کار)](https://chams.gg/forum/how-anti-cheat-works).

نکته: نام فرایندها و درایورها از منابع جامعه‌ای است و در بعضی موارد رسمی نیست. قبل از کدگذاری، فهرست باید با نصب واقعی هر بازی تأیید شود.

## ۲. سیاست تزریق برای اوверلی (تیکت‌های ۰۷ و ۰۸)

قاعده‌ها به ترتیب اولویت:

1. **اگر هر یک از نشانه‌های جدول بالا در پوشه بازی یا سرویس‌های فعال دیده شود**، بازی «ضد-تقلب دار» است و **تزریق ممنوع** است؛ فقط روش تیکت ۰۷ (ETW + پنجره شفاف).
2. **اگر بازی از Steam یا Epic نیست و هیچ نشانه‌ای پیدا نشد**، بازی «نامشخص» است. پیش‌فرض **بدون تزریق** است. تزریق فقط با تأیید صریح کاربر برای همان بازی فعال می‌شود.
3. **اگر بازی ضد-تقلب ندارد و تأیید کاربر وجود دارد**، تزریق مجاز است (تیکت ۰۸).
4. هیچ‌وقت تزریق در فرایندهای سیستمی یا ضد-ویروس انجام نمی‌شود.

## ۳. نتیجه برای بازی‌های هدف

- **Rainbow Six Siege:** BattlEye (`BEDaisy.sys`، `BEService.exe`). پس **بدون تزریق**، فقط روش ETW.
- **بازی‌های exe مستقل:** اغلب بدون ضد-تقلب، ولی هر کدام باید با قاعده بالا بررسی شود.

## ۴. ریسک‌ها

- تزریق در بازی‌های ضد-تقلب ممکن است باعث بن یا بلاک شدن شود، حتی اگر نیت خوب باشد.
- سیاست «نامشخص = بدون تزریق» از ریسک بن جلوگیری می‌کند ولی بعضی بازی‌ها را از امکانات تزریق محروم می‌کند. این یک مصالحه است.
- شناسایی بر اساس نام فرایند قابل دور زدن است؛ به همین دلیل پیش‌فرض امن است و فقط با تأیید کاربر تزریق می‌شود.

## ۵. سؤال‌های باز برای تأیید مالک

1. آیا قاعده «نامشخص = بدون تزریق» مورد قبول است؟
2. آیا تأیید کاربر برای هر بازی جداگانه باشد یا یک بار برای همیشه؟
3. آیا Riot Vanguard (با بارگذاری در بوت) باید در فهرست «همیشه فعال» هم شناسایی شود؟
