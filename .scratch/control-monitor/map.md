# نقشه تیکت‌های control-monitor

مرجع محصول: `docs/PRODUCT_SPEC.md`. بررسی مخزن: `REPO-REVIEW.md`.

| # | عنوان | دسته | نوع | وضعیت | وابستگی |
|---|---|---|---|---|---|
| 01 | بازنویسی محدوده محصول و ADR | مستندات | task | ready-for-agent | None (can start immediately) |
| 02 | اجرای همراه ویندوز با دسترسی ادمین | سیستم/راه‌اندازی | task | ready-for-agent | None (can start immediately) |
| 03 | اسکن و اجرای بازی‌ها | لانچر بازی | task | ready-for-agent | None (can start immediately) |
| 04 | ثبت زمان بازی و نشست‌ها | تحلیل بازی | task | ready-for-agent | 03 |
| 05 | تنظیمات پیشنهادی بازی بر اساس سخت‌افزار | تحلیل بازی | task | ready-for-agent | 03 |
| 06 | تحقیق: شناسایی ضد-تقلب‌ها | تحقیق | research | ready-for-human | None (can start immediately) |
| 07 | اورلی FPS بدون تزریق | اورلی | task | ready-for-agent | 04, 06 |
| 08 | اورلی FPS با تزریق (بازی‌های بدون ضد-تقلب) | اورلی | task | ready-for-agent | 07 |
| 09 | اسپایک درایور فن و RGB | کنترل سخت‌افزار | research | ready-for-human | None (can start immediately) |
| 10 | شناسایی و نمایش هر فن به‌صورت جدا | کنترل سخت‌افزار | task | ready-for-agent | 09 |
| 11 | کنترل دستی فن | کنترل سخت‌افزار | task | ready-for-agent | 10 |
| 12 | سیاست خودکار فن (آستانه، تایمر بیکاری، هیسترزیس) | کنترل سخت‌افزار | task | ready-for-agent | 11 |
| 13 | افکت‌های RGB/ARGB | کنترل سخت‌افزار | task | ready-for-agent | 09 |
| 14 | بنچمارک DNS و فهرست رتبه‌بندی‌شده | شبکه | task | ready-for-agent | None (can start immediately) |
| 15 | مانیتور ترافیک برنامه‌ها در بازی | شبکه | task | ready-for-agent | 04 |
| 16 | تحقیق: روش سنجش پینگ به گوگل و یوبی‌سافت | تحقیق | research | ready-for-human | None (can start immediately) |
| 17 | تعویض خودکار DNS در بازی | شبکه | task | ready-for-agent | 14, 15, 16 |
| 18 | حالت گیمینگ و بستن برنامه‌های مزاحم | حالت گیمینگ | task | ready-for-agent | 04 |

## ترتیب اجرا

- همزمان می‌توانند شروع کنند (بدون وابستگی): 01، 02، 03، 06، 09، 14، 16.
- تحقیق‌ها (06، 09، 16) برای انسان هستند؛ خروجی‌شان قبل از تیکت‌های وابسته تأیید شود.
- هر تیکت باید CI ویندوز را سبز نگه دارد.

## پروتکل حلقه برای ساب‌ایجنت‌ها

1. هر ساب‌ایجنت فقط یک تیکت را بر عهده دارد و فایل آن را می‌خواند.
2. اول تست‌های TDD را می‌نویسد، push می‌کند و منتظر CI قرمز می‌ماند.
3. پیاده‌سازی می‌کند و push می‌کند؛ تا وقتی همه نیازمندی‌ها و CI سبز نشده، ادامه می‌دهد.
4. گزارش نهایی: نیازمندی‌های انجام‌شده، تست‌ها، لینک اجرای CI و نتیجه.
5. مدیر (این گفتگو) گزارش را بررسی و در شاخه اصلی یکپارچه می‌کند.

## یادداشت‌ها

## Decisions so far
- (empty)

## برنامه اجرا با لینک‌ها (پیش‌نیازها اول)

هر کار فقط وقتی شروع می‌شود که وابستگی‌هایش کامل و سر شاخه‌شان سبز باشد.

### شاخه ۱: مستندات
1. [01 — بازنویسی محدوده محصول و ADR](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/01-scope-reset-docs.md) — وابستگی: بدون

### شاخه ۲: راه‌اندازی
1. [02 — اجرای همراه ویندوز با دسترسی ادمین](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/02-autostart-elevation.md) — وابستگی: بدون

### شاخه ۳: کتابخانه بازی
1. [03 — اسکن و اجرای بازی‌ها](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/03-game-library-scan-launch.md) — وابستگی: بدون
2. [04 — ثبت زمان بازی و نشست‌ها](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/04-play-time-tracking.md) — وابستگی: 03
3. [05 — تنظیمات پیشنهادی بازی بر اساس سخت‌افزار](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/05-game-settings-recommendation.md) — وابستگی: 03
4. [15 — مانیتور ترافیک برنامه‌ها در بازی](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/15-network-app-monitor.md) — وابستگی: 04
5. [18 — حالت گیمینگ و بستن برنامه‌های مزاحم](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/18-gaming-mode-nuisance-apps.md) — وابستگی: 04

### شاخه ۴: تحقیق ضد-تقلب
1. [06 — تحقیق: شناسایی ضد-تقلب‌ها](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/06-anticheat-detection-research.md) — وابستگی: بدون
2. [07 — اورلی FPS بدون تزریق](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/07-fps-overlay-no-injection.md) — وابستگی: 04, 06
3. [08 — اورلی FPS با تزریق (بازی‌های بدون ضد-تقلب)](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/08-fps-overlay-injection.md) — وابستگی: 07

### شاخه ۵: فن و RGB
1. [09 — اسپایک درایور فن و RGB](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/09-fan-driver-spike.md) — وابستگی: بدون
2. [10 — شناسایی و نمایش هر فن به‌صورت جدا](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/10-fan-identification.md) — وابستگی: 09
3. [11 — کنترل دستی فن](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/11-manual-fan-control.md) — وابستگی: 10
4. [12 — سیاست خودکار فن (آستانه، تایمر بیکاری، هیسترزیس)](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/12-automatic-fan-policy.md) — وابستگی: 11
5. [13 — افکت‌های RGB/ARGB](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/13-rgb-arg-effects.md) — وابستگی: 09

### شاخه ۶: DNS
1. [14 — بنچمارک DNS و فهرست رتبه‌بندی‌شده](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/14-dns-benchmark-ranking.md) — وابستگی: بدون

### شاخه ۷: تحقیق پینگ
1. [16 — تحقیق: روش سنجش پینگ به گوگل و یوبی‌سافت](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/16-ping-measurement-research.md) — وابستگی: بدون

### شاخه ۸: تعویض DNS (پس از ۱۴، ۱۵، ۱۶)
1. [17 — تعویض خودکار DNS در بازی](https://github.com/Mousapour-Lab/titan-control/blob/arena/8816d5e4-titan-control/.scratch/control-monitor/issues/17-automatic-dns-switch.md) — وابستگی: 14, 15, 16

