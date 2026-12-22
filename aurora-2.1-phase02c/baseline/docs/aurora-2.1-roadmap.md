# AURORA 2.1 — дорожная карта

| Этап | Статус | Проверяемый объём |
|---|---|---|
| Phase 00 · Baseline | Выполнен локально | Снимок исправленного рабочего дерева AURORA 2.0, ветка feat/aurora-2.1, инвентаризация сборки и существующих механизмов |
| Phase 01 · Core Infrastructure | Выполнен в рамках этапа | Очередь, Центр операций, история, экспорт, откат одной настройки и три интеграции с рабочими операциями |
| Phase 02A · Duplicate Finder и SHA-256 | Выполнен локально | Точные дубликаты, пакетный SHA-256, предпросмотр PNG, отмена, история и CSV |
| Phase 02B · Similar Images и EXIF | Выполнен локально | dHash, сравнение, Metadata, проверка Win11 WebView2 и замеры до 10 000 изображений |
| Phase 02C · File Inspector | Запланирован | File Details, File Compare и ZIP Inspector |
| Phase 02D · Storage Insights и QA | Запланирован | Largest Files, Empty Folders, Scan Coverage и сквозная проверка Phase 02 |
| Phase 03 · Network Intelligence | Запланирован | Расширенная диагностика сети |
| Phase 04 · System Management | Запланирован | Приложения, службы и безопасные системные операции |
| Phase 05 · System Diagnostics | Запланирован | Сводки диагностических модулей |
| Phase 06 · Toolbox | Запланирован | Локальные инструменты |
| Phase 07 · Visual & UX | Запланирован | Темы, доступность и улучшения взаимодействия |
| Phase 08 · Final QA & Release | Запланирован | Матрица Windows QA и сборка релиза |

Архитектура AURORA Core описана в [aurora-core.md](aurora-core.md). Реализация и замеры Phase 02A–02B описаны в [storage-intelligence.md](storage-intelligence.md). Phase 03 открывается после 02C–02D и общей приёмки Storage Intelligence.

