# AURORA 2.1 — дорожная карта

| Этап | Статус | Проверяемый объём |
|---|---|---|
| Phase 00 · Baseline | Выполнен локально | Снимок исправленного рабочего дерева AURORA 2.0, ветка feat/aurora-2.1, инвентаризация сборки и существующих механизмов |
| Phase 01 · Core Infrastructure | Выполнен в рамках этапа | Очередь, Центр операций, история, экспорт, откат одной настройки и три интеграции с рабочими операциями |
| Phase 02A · Duplicate Finder и SHA-256 | Выполнен локально | Точные дубликаты, пакетный SHA-256, предпросмотр PNG, отмена, история и CSV |
| Phase 02B · Similar Images и EXIF | Выполнен локально | dHash, сравнение, Metadata, проверка Win11 WebView2 и замеры до 10 000 изображений |
| Phase 02C · File Inspector | Реализован локально | File Details, File Compare, ZIP Inspector, Windows WebView2 и замеры на контрольных данных |
| Phase 02D · Storage Insights и QA | Выполнен локально | Largest Files, Empty Folders, Scan Coverage, распределение, исправление ZIP, Windows WebView2 и проверка обновлённого sidecar |
| Phase 03A · Network Intelligence | Выполнен локально | IP Profile, IP Carrier, DNS Lookup, SSL Inspector и Windows WebView2 |
| Phase 03B · Диагностика сети и DNS Benchmark | Выполнен локально | DNS Benchmark, диагностика, монитор задержки и экспорт проверены в debug Windows WebView2 |
| Phase 04A · App Manager | Выполнен локально | Инвентаризация Windows, Inspector, измерение, снимки, экспорт и Windows WebView2 |
| Phase 04B · Services Manager | Реализован локально | SCM, Service Inspector, зависимости, события, снимки и экспорт |
| Phase 04C · Debloat и расширенная очистка | Реализован локально | Центр очистки, проверенный снимок файлов, компоненты, остатки, History и экспорт |
| Phase 04D · Process Intelligence | Реализован локально | История, анализ нагрузки, запись, сравнение и диагностика. Ключевые сценарии подтверждены в debug WebView2, приёмка производительности частичная. |
| Phase 05A · Hardware & BIOS Diagnostics | Реализован локально, приёмка частичная | Конфигурация, BIOS/UEFI, датчики, Windows Security, SMART, драйверы и аппаратный отчёт |
| Phase 05B · Общая диагностика | Реализован локально, приёмка проходит отдельно | Планы проверок, находки, события, снимки, сравнение и отчёт |
| Phase 06 · Toolbox | Реализован локально, приёмка WebView2 открыта | 12 локальных инструментов, общие компоненты, ограниченные фоновые операции и конфиденциальность |
| Phase 07 · Visual & UX | Реализован локально, приёмка Windows отдельно | Темы, профиль оформления, поиск, контекстная справка, уведомления и настройки автоэкспорта |
| Phase 08A · Независимый аудит | Завершён, Release Blocked | [Аудит и условия выпуска](audit/aurora-2.1-independent-audit.md) |
| Phase 08B.1 · Security & System Safety | Локальные проверки прошли, нативная приёмка открыта | [IPC, Scripts, Sidecar, Power Manager, Network Optimizer](audit/phase-08b-1-report.md) |
| Phase 08B.2 · File Safety & Privacy | Локальные регрессии прошли, нативная приёмка открыта | [Архивы, Drop, сеть, экспорт и инспектор](audit/phase-08b-2-report.md) |
| Phase 08B.3 · Data Integrity & Reliability | Код и локальные проверки, нативная приёмка открыта | [Телеметрия, диагностика, снимки, сеть, History и индексы](audit/phase-08b-3-report.md) |
| Phase 08B.4 · Performance & Polish | Шесть продуктовых ID обработаны локально, 51 из 55 всего | [Регрессии и границы приёмки](audit/phase-08b-4-report.md) · [Профиль](audit/phase-08b-4-performance.md) |
| Phase 08B.5 · Stabilization Review & Release Readiness | 55 из 55 рассмотрены, Release Blocked | [Сверка](audit/aurora-2.1-stabilization-summary.md) · [Предложение по составу](audit/aurora-2.1-release-scope.md) |
| Phase 08C.1 · Release Candidate & Environment Validation | Локальная работа выполнена, внешние условия открыты | [Контрольная точка RC1](audit/phase-08c-1-report.md) |
| Phase 08C.1A · Startup Manager Final Fix & RC Refresh | Локальные исправления и RC2, Release Blocked | [Контрольная точка RC2](audit/phase-08c-1a-report.md) |
| Phase 08C.2 · Native Functional Acceptance | Ожидает отдельного старта | [Нативная матрица Windows](audit/aurora-2.1-native-acceptance-matrix.md) |
| Phase 08C.3 · Performance & Stability Acceptance | Ожидает отдельного старта | [PERF-01 и PERF-02](audit/aurora-2.1-native-acceptance-matrix.md) |
| Phase 08C.4 · Installer, Upgrade & Final Release Gate | Ожидает отдельного старта | [Чек-лист допуска](audit/aurora-2.1-release-checklist.md) |

Архитектура AURORA Core описана в [aurora-core.md](aurora-core.md). Реализация, ограничения и замеры Phase 02A–02D описаны в [storage-intelligence.md](storage-intelligence.md). Реализация и замеры Phase 03A–03B описаны в [network-intelligence.md](network-intelligence.md). Раздел приложений описан в [app-manager.md](app-manager.md). Раздел служб описан в [services-manager.md](services-manager.md). Phase 04C описан в [cleanup-center.md](cleanup-center.md) и [windows-components.md]. Для Phase 04D см. [Process Intelligence и результаты приёмки](process-intelligence.md). Phase 05A описана в [System Diagnostics](system-diagnostics.md) и [границах доверия датчиков](hardware-telemetry-security.md). Движок и результаты Phase 05B описаны в [Diagnostic Engine](diagnostic-engine.md). Отдельная приёмка production-сборки остаётся в контуре финальной проверки релиза. [Инструменты Phase 06](toolbox.md). Оформление и приёмка Phase 07 описаны в [дизайн-системе](design-system.md) и [Visual & UX](visual-ux.md).

Долгосрочный план вынесен в отдельную версию. [AURORA 2.2 · AI Update](aurora-2.2-ai-roadmap.md)
