# گزارش شاخه ۵: فن و RGB (تیکت‌های ۰۹ تا ۱۳)

- **شاخه:** `arena/c387168d-titan-control`
- **تاریخ:** 2026-12-28
- **مخزن:** `Mousapour-Lab/titan-control`
- **کامیت‌ها:**
  - `40d74c8` — `feat(fan,rgb): implement Branch 5 tickets 09-13 (ADR, fan ID/control/policy, RGB effects)`
  - `c20f88d` — `style(fan,rgb): apply cargo fmt line wraps`

---

## ۱. خلاصه‌ی کارهای انجام‌شده به‌تفکیک تیکت

### تیکت ۰۹: اسپایک درایور فن و RGB (`ready-for-human`)
- **فایل‌ها:**
  - `docs/ADR/0006-fan-rgb-low-level-driver-path.md`
  - `docs/fixtures/fan-read-sample.json` (فقط‌خواندنی، بدون هیچ دستور نوشتن)
- **نیازمندی‌ها:**
  - **R1 (انجام شد):** مقایسه‌ی `WinRing0` با جایگزین‌ها (`PawnIO`، `LibreHardwareMonitor`، SDK سازندگان، `OpenRGB`) از نظر پشتیبانی مادربرد، امضای دیجیتال، لیست مسدودسازی Windows Defender / HVCI و مجوز.
  - **R2 (باز — نیازمند انسان):** تست فیزیکی روی حداقل دو مادربرد واقعی (نمونه‌های پیشنهادی: Nuvoton NCT6798D و ITE IT8688E) خارج از محیط CI.
  - **R3 (انجام شد):** تصمیم معماری (رد `WinRing0`، انتخاب مدل مبتنی بر رضایت کاربر با اولویت `PawnIO` و `OpenRGB`) + جدول دسترسی SMBus/ISA/Super I/O و کنترلرهای فن.
  - **R4 (انجام شد):** مستندسازی ریسک‌های امنیتی (BYOVD، آسیب حرارتی، تداخل SMBus/آنتی‌ویروس) و الزام رضایت صریح کاربر.

### تیکت ۱۰: شناسایی و نمایش هر فن به‌صورت جدا
- **فایل:** `apps/titan-desktop/src/fan.rs`
- **نیازمندی‌ها:**
  - **R1 (انجام شد — منطق هسته):** نگاشت `SensorReading`های دارای واحد `Unit::RevolutionsPerMinute` به `FanInfo` شامل `id`، `name`، `rpm`، `status` و `source`.
  - **R2 (انجام شد — منطق هسته):** شناسایی خودکار و دستی فن‌های محافظت‌شده (CPU AIO / Pump / Radiator / GPU / VGA) با برچسب `محافظت‌شده` (`PROTECTED_LABEL_FA`).
  - **R3 (انجام شد — منطق هسته):** رد مقادیر صفر، منفی، غیرمتناهی یا بالای `20_000 RPM` به‌عنوان `FanReadingStatus::Unavailable` (بدون مقدار حدسی).
  - **R4 (باز برای ایجنت اصلی):** نمایش لیست `FanInfo` در صفحه‌ی `Hardware` در `apps/titan-desktop/ui/main.slint`.
- **تست‌های واحد اضافه‌شده:**
  - `maps_valid_readings_and_labels_protected_fans`
  - `rejects_zero_negative_and_out_of_range_rpm_as_unavailable`

### تیکت ۱۱: کنترل دستی فن
- **فایل:** `apps/titan-desktop/src/fan.rs`
- **نیازمندی‌ها:**
  - **R1 (انجام شد):** رد درخواست تغییر سرعت برای فن‌های محافظت‌شده (`FanWriteError::ProtectedFan`).
  - **R2 (انجام شد):** اعمال حداقل و حداکثر سرعت امن (`FanSpeedLimits`، پیش‌فرض ۲۵ تا ۱۰۰ درصد).
  - **R3 (انجام شد):** بازگشت به سرعت قبلی (rollback) در صورت خطای `FanBackend`.
  - **R4 (انجام شد):** ثبت همه‌ی تلاش‌ها (موفق و ناموفق) در `FanControlService::change_log` و لاگ `tracing`.
- **تست‌های واحد اضافه‌شده:**
  - `rejects_manual_speed_change_for_protected_fan`
  - `enforces_min_and_max_speed_limits`
  - `rolls_back_to_previous_value_on_backend_error`

### تیکت ۱۲: سیاست خودکار فن (آستانه، تایمر بیکاری، هیسترزیس)
- **فایل:** `apps/titan-desktop/src/fan.rs`
- **نیازمندی‌ها:**
  - **R1 (انجام شد):** ماشین حالت خالص `evaluate_fan_policy` با آستانه‌ی خاموش/روشن و هیسترزیس (پیش‌فرض خاموش زیر ۴۵°C و روشن بالای ۵۲°C).
  - **R2 (انجام شد):** تایمر بیکاری قابل تزریق با ساعت `now_ms`.
  - **R3 (انجام شد):** فن محافظت‌شده تحت هیچ دما یا باری هرگز مقدار `0` نمی‌گیرد.
  - **R4 (انجام شد):** امکان غیرفعال‌سازی سیاست (`FanPolicyConfig::enabled = false`).
- **تست‌های واحد اضافه‌شده:**
  - `hysteresis_prevents_oscillation`
  - `idle_timer_delays_stop_with_injected_clock`
  - `protected_fan_never_turns_off_across_temperatures`
  - `high_load_keeps_fan_running_even_when_cool`
  - `disabled_policy_returns_none`

### تیکت ۱۳: افکت‌های RGB/ARGB
- **فایل:** `apps/titan-desktop/src/rgb.rs`
- **نیازمندی‌ها:**
  - **R1 (انجام شد):** سه افکت `Wave`، `Breathing` و `TempCycle` (مرتبط با دما یا بار CPU).
  - **R2 (انجام شد):** ساختار `RgbConfig` برای نگهداری افکت، رنگ پایه و رنگ خروج.
  - **R3 (انجام شد):** تابع `exit_frame` برای خاموش کردن یا بازگرداندن رنگ پیش‌فرض در خروج برنامه.
  - **R4 (انجام شد):** تابع `theme_base_color` هماهنگ با تم‌های `ViceCity`، `Cyberpunk` و `Tactical`.
- **تست‌های واحد اضافه‌شده:**
  - `renders_frames_for_all_effects_with_valid_channels`
  - `wave_varies_across_leds_at_fixed_time`
  - `maps_temperature_and_load_boundaries`
  - `exit_frame_defaults_to_off`
  - `theme_base_colors_match_all_themes`

---

## ۲. وضعیت CI

- **اجرای قبلی (`40d74c8`):** ناموفق فقط در مرحله‌ی `Check formatting` (`cargo fmt`) — https://github.com/Mousapour-Lab/titan-control/actions/runs/52297746233
- **اجرای جدید (`c20f88d`):** پس از اصلاح formatting، در حال اجرا روی Windows x64 — https://github.com/Mousapour-Lab/titan-control/actions/runs/52298935379

---

## ۳. کارهای باقی‌مانده برای ایجنت اصلی و انسان

1. بررسی نتیجه‌ی نهایی اجرای CI `52298935379` (و رفع هر خطای احتمالی `check`/`test`).
2. **تیکت ۰۹ (انسان):** تست فیزیکی روی حداقل دو مادربرد واقعی و به‌روزرسانی وضعیت ADR 0006 (شماره‌گذاری پس از یکپارچه‌سازی با ADR 0005 جهت محصول).
3. **سیم‌کشی UI:** اتصال `FanInfo`، `FanControlService`، `evaluate_fan_policy` و `RgbConfig` به صفحات `Hardware` و `Settings` در `apps/titan-desktop/ui/main.slint` و `apps/titan-desktop/src/main.rs`.
4. **اتصال درایور واقعی:** پیاده‌سازی `FanBackend` پس از تأیید مسیر درایور در تیکت ۰۹ و دریافت رضایت صریح کاربر.
