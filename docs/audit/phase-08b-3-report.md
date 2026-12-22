# AURORA 2.1 · Phase 08B.3 · Data Integrity & Reliability

**22 находки обработаны локально. Release Blocked.**

База Phase 08B.2 совпала по всем 426 SHA-256 вне самого реестра исправлений. Реестр содержит 23 уникальные записи. Ветка `feat/aurora-2.1`, HEAD `9c7c653ae678d48eb4ede605d1099836b35fe318`, staged diff пуст.

Контрольная копия до изменений содержит 427 файлов. Манифест `C:/Users/q5947/Desktop/Nexus/aurora-phase08b3-prechange-2026-12-04-1e644370e359/manifest.json`, SHA-256 `f4b94e250f43c5a9fe626f2f7a1ac718f85ea4495607b02ecbce677563af1271`. Build-кеши и ранее собранные бинарники в копию рабочего дерева не включались.

Общий stabilization plan группирует работу по приоритетам и зависимостям, без отдельного списка для 08B.3. Здесь применяется список из задания Phase 08B.3, включая исходные приоритеты и релизные условия.

## Проверенные и открытые группы

- [x] Hardware Monitor · Rust и TypeScript проверены, нативная матрица открыта · A08-HW-002, A08-HW-003, A08-HW-004, A08-HW-005
- [x] System Diagnostics · локальные регрессии прошли, нативные источники открыты · A08-DIA-001, A08-DIA-002, A08-DIA-003, A08-DIA-004, A08-DIA-005
- [x] Cleanup Center · локальные регрессии прошли, нативная приёмка открыта · A08-CLN-002, A08-CLN-003, A08-CLN-004
- [x] System Management · локальные регрессии прошли, нативная приёмка открыта · A08-SYS-001, A08-SYS-002, A08-SYS-005
- [x] Network Intelligence · локальные регрессии прошли, нативная приёмка открыта · A08-NET-006, A08-NET-007
- [x] AURORA Core · локальные регрессии прошли, нативная приёмка открыта · A08-COR-001, A08-COR-003
- [x] Storage Intelligence · локальные регрессии прошли, нативная приёмка открыта · A08-STO-005, A08-STO-007, A08-STO-010

## Сопоставление с исходным аудитом

Полные доказательства и исходные ссылки сохранены в [реестре Phase 08A](aurora-2.1-findings.json).

| ID | Приоритет | Группа / компонент | Исходное название | Доказательство | Релизное условие |
|---|---|---|---|---|---|
| A08-HW-002 | P1 | Hardware Monitor / Hardware Monitor | устаревшая телеметрия после автостарта | [Техническая запись](work-network-hardware.md#L120) | required |
| A08-HW-003 | P2 | Hardware Monitor / Hardware Monitor | размер сообщения и свежесть протокола | [Техническая запись](work-network-hardware.md#L128) | not-required |
| A08-HW-004 | P2 | Hardware Monitor / Hardware Monitor | свежесть отдельных измерений после ошибок устройств | [Техническая запись](work-network-hardware.md#L136) | conditional |
| A08-HW-005 | P2 | Hardware Monitor / Hardware Monitor | обработка завершения при отказе принудительной остановки | [Техническая запись](work-network-hardware.md#L144) | conditional |
| A08-DIA-001 | P2 | System Diagnostics / System Diagnostics | Quick PnP объявляет полным неполное наблюдение | [Техническая запись](work-management-diagnostics.md#L186) | not-required |
| A08-DIA-002 | P2 | System Diagnostics / System Diagnostics | Кеши приложений и автозагрузки получают текущее время проверки | [Техническая запись](work-management-diagnostics.md#L194) | not-required |
| A08-DIA-003 | P2 | System Diagnostics / System Diagnostics | Верхняя граница выполнения из реестра не применяется движком | [Техническая запись](work-management-diagnostics.md#L202) | not-required |
| A08-DIA-004 | P2 | System Diagnostics / System Diagnostics | Сравнение DIMM опирается на порядок перечисления | [Техническая запись](work-management-diagnostics.md#L210) | not-required |
| A08-DIA-005 | P3 | System Diagnostics / System Diagnostics | Таймаут HVCI/VBS отображается как обычная недоступность | [Техническая запись](work-management-diagnostics.md#L218) | not-required |
| A08-CLN-002 | P2 | Cleanup Center / Cleanup Center | Неполный поиск профилей браузеров отображается как полный | [Техническая запись](work-storage.md#L67) | conditional |
| A08-CLN-003 | P2 | Cleanup Center / Cleanup Center | App Leftovers смешивает поколения инвентаря приложений | [Техническая запись](work-storage.md#L80) | conditional |
| A08-CLN-004 | P3 | Cleanup Center / Cleanup Center | Неполный ответ CIM способен отображаться как полный список | [Техническая запись](work-storage.md#L89) | not-required |
| A08-SYS-001 | P2 | System Management / App Manager | Покрытие снимков приложений | [Техническая запись](work-management-diagnostics.md#L25) | not-required |
| A08-SYS-002 | P2 | System Management / Services Manager | Сравнение текущего и кешированного состояния службы | [Техническая запись](work-management-diagnostics.md#L45) | not-required |
| A08-SYS-005 | P2 | System Management / Process Intelligence | Повторное чтение и агрегация записи на каждую страницу | [Техническая запись](work-management-diagnostics.md#L65) | not-required |
| A08-NET-006 | P2 | Network Intelligence / SSL Inspector | SSL Inspector удерживает прежний набор корней до перезапуска | [Техническая запись](work-network-hardware.md#L17) | not-required |
| A08-NET-007 | P2 | Network Intelligence / Network Diagnostics | Отсутствие default route даёт ложный критический вывод | [Техническая запись](work-network-hardware.md#L25) | not-required |
| A08-COR-001 | P2 | AURORA Core / History | Запись History может превысить лимит его собственного чтения | [Техническая запись](aurora-2.1-independent-audit.md#L57) | not-required |
| A08-COR-003 | P2 | AURORA Core / History | Временная ошибка History сохраняется до перезапуска | [Техническая запись](aurora-2.1-independent-audit.md#L75) | not-required |
| A08-STO-005 | P2 | Storage Intelligence / Storage Intelligence | Storage Analyzer сохраняет весь индекс без лимита объектов и размера | [Техническая запись](work-storage.md#L102) | conditional |
| A08-STO-007 | P2 | Storage Intelligence / Storage Intelligence | Защита вложенных каталогов сканирования основана на раздельной проверке пути | [Техническая запись](work-storage.md#L120) | required |
| A08-STO-010 | P2 | Storage Intelligence / Storage Intelligence | Largest Files повторно собирает все совпадения при любой странице | [Техническая запись](work-storage.md#L162) | conditional |

## Точка продолжения

При возобновлении сверить итоговый манифест и [реестр исправлений](aurora-2.1-remediation.json). Код Phase 08B.3 и локальные проверки готовы для отдельного старта Phase 08B.4. Нативные сценарии Phase 08B.3 остаются открыты. Из десяти оставшихся ID для следующего подэтапа применять только область его отдельного задания. Повторно проверить свежий Sidecar и его совместимость с протоколом v1 на чистом Windows-стенде. Предыдущие отчёты Phase 08A, 08B.1 и 08B.2 сохраняются как историческое свидетельство.

## Hardware Monitor · локальная контрольная точка

| ID | Изменение | Локальная регрессия | Открыто |
|---|---|---|---|
| A08-HW-002 | Привязка кеша к поколению при чтении IPC, диагностики и фоновой истории. UI отбрасывает несовпавшие ответы. | `hwmon_generation_rejects_old_cache_replay_and_closed_stream` | Автоперезапуск актуальной пары Sidecar и WebView2, включая переход до первого пакета. |
| A08-HW-003 | Протокол v1, последовательность и возраст кадра, лимиты строк и коллекций, явный обрыв потока. | `accepts_boundary_and_rejects_oversize_and_truncation`, `hwmon_accepts_partial_snapshots_but_requires_a_valid_handshake` | Проверка совместимости свежей поставки и отказ при старом Sidecar. |
| A08-HW-004 | Цикл публикации исключает каналы устройств с ошибкой обновления и маркирует частичность. Причина отсутствующего CPU Package сохранена. | Rust fixture различает измеренный 0%, отсутствующий датчик, частичный пакет и предыдущий образец. Managed-fixture подтвердил отказ одного устройства, измеренный ноль второго и восстановление следующего цикла. | Матрица CPU Package, CPU Load, частот, GPU Load/Temperature и Storage Temperature на поддерживаемом оборудовании. |
| A08-HW-005 | Ограничено ожидание до и после принудительной остановки. При неподтверждённом завершении сохраняется дескриптор и блокируется параллельный запуск Sidecar. | `stop_bounds_wait_when_kill_is_denied_or_exit_is_unconfirmed` | Поведение процесса и труб на чистом Windows x64 стенде. |

Целевой Rust-фильтр `hwmon` выполнил 10 тестов. TypeScript, `git diff --check` и изолированная Release-сборка .NET 10.0.404 прошли. Управляемая регрессия выполнилась с подставными устройствами. TrayHud по прежним полномочиям читает локальную CPU/RAM телеметрию. Отказ обращения очищает его отображение, отсутствие датчика CPU Load передаётся как отдельное значение. Ограничение повышенного запуска сохранено.

## System Diagnostics · локальная контрольная точка

| ID | Изменение | Локальная регрессия | Открыто |
|---|---|---|---|
| A08-DIA-001 | Quick передаёт пропуски и усечение PnP. Положительные доказательства остаются, вывод по необследованным строкам неопределён. | `pnp_preserves_observed_failures_and_marks_unseen_coverage` | Реальный Win32_PnPEntity с отключёнными и недоступными устройствами. |
| A08-DIA-002 | App Manager и Startup передают дату исходной инвентаризации. Нет даты или снимок старше 15 минут явно маркируются. | `cached_observations_keep_the_original_time_and_mark_staleness` | Возраст в карточке WebView2, History и трёх форматах экспорта. |
| A08-DIA-003 | Ограничено ожидание адаптеров по реестру. Один активный вызов на провайдер, отмена сохраняет ранее полученные свидетельства. | `provider_deadline_returns_without_waiting_for_a_blocked_provider`, `execution_continues_past_timeout_and_retains_partial_after_cancel` | На нативных блокировках проверить восстановление провайдера после таймаута и состав частичного отчёта. |
| A08-DIA-004 | Метрики DIMM сравниваются по уникальной паре слот и банк. Неидентифицируемые записи снижают покрытие. Смена версии правил отражается в сравнении. | `dimm_comparison_keys_are_stable_under_reordering`, `missing_check_is_only_a_coverage_change` | OEM SMBIOS с уникальными и повторяющимися локаторами. |
| A08-DIA-005 | Статус Win32_DeviceGuard передаётся в результат проверки. Таймаут отличим от отказа доступа. | `platform_security_provider_timeout_remains_timed_out` | Нативные CIM, Device Guard и VBS с обычным токеном. |

Фильтр Rust `system_diagnostics` выполнил 27 тестов, два опциональных нативных теста остались открыты. Синтетические прогоны Quick, Full и Custom, экспорт, отмена и opt-in внешней диагностики прошли.

## Cleanup Center · локальная контрольная точка

- A08-CLN-002. Поиск профилей входит в срок категории, проверяет отмену и передаёт усечение, ошибки доступа и исключения. Пустой и недоступный результаты отображаются отдельно. `browser_discovery_distinguishes_empty_excluded_capped_and_cancelled` прошёл на временных деревьях.
- A08-CLN-003. App Leftovers удерживает одно поколение списка приложений, путей и связей SCM. `cleanup_keeps_captured_inventory_after_refresh` подтвердил смену инвентаря.
- A08-CLN-004. Нормализация CIM сохраняет Unicode, отличает отсутствующее состояние и передаёт неполноту при отброшенных строках. `optional_features_keep_unicode_and_propagate_dropped_rows` прошёл.

Фильтр Rust `cleanup` выполнил 13 тестов. Нативная приёмка открыта для ограниченных профилей, гонки UI, CIM и состояния свободного места после удаления в выделенной песочнице.

## Network Intelligence · локальная контрольная точка

- A08-NET-006. SSL Inspector заново читает системные корни для каждого запроса. Пустой и неполный ответ источника выдаёт ошибку; штатная проверка сертификатов сохранена. `reloads_trust_store_on_each_inspection_and_recovers_after_failure` прошёл с подставным хранилищем.
- A08-NET-007. Маршрут по умолчанию и независимая доступность целей оцениваются отдельно. Отсутствие активных интерфейсов остаётся самостоятельным критическим фактом. `missing_default_route_with_independent_success_is_not_critical` прошёл.

Фильтр Rust `network_intelligence` выполнил 9 тестов с синтетическими данными. Нативная приёмка открыта для изменения доверия Windows и маршрутизируемого VPN-стенда с явным сетевым согласием. Расчёт квантилей выполняется по ответам. Сводка сохраняет метод и число наблюдений; неуспешные пробы исключаются из числовой статистики.

## AURORA Core · локальная контрольная точка

- A08-COR-001. Запись History применяет тот же предел 4 МиБ, что и чтение. Ошибка сохраняет прежний файл и отражается в результате операции. `history_size_boundary_preserves_existing_data_on_failed_save` прошёл для точной границы и следующего байта.
- A08-COR-003. Временная занятость профиля повторно проверяется после 250 мс. Постоянный отказ и неизвестная будущая схема остаются видимыми. `history_retries_busy_profile_and_preserves_future_schema` прошёл с двумя экземплярами модели.

Фильтр Rust `aurora_core` выполнил 12 тестов, включая отмену на границе завершения, восстановление прерванных записей, атомарную публикацию и проверенный каталог автоматического экспорта. Сбой сохранения отражается в предупреждении операции. Нативная приёмка открыта для двух окон, перезапуска, сбоя I/O и согласования уведомлений с History в WebView2.


## System Management · контрольная точка

- A08-SYS-001. Инвентарь передаёт пропуски и усечение реестра. Сравнение не подтверждает исчезновение по неполному или старому снимку. Регрессия `snapshot_reports_disappearance_without_inventing_uninstall_and_compares_versions`.
- A08-SYS-002. Состояние службы сохраняется с датой чтения. Ошибка перечитывания исключает неподтверждённый runtime из сравнения. Регрессия `runtime_is_distinct_from_config_and_rollback_is_unavailable`.
- A08-SYS-005. Для сохранённой записи кешируются результат агрегации и последний порядок строк. Библиотека проверяет доступность и ревизию файла, изменение пересчитывает срез. Идентичность процесса остаётся PID + Creation FILETIME. Регрессия `recorded_overview_loads_once_per_revision_and_changes_page_safely`.

Startup подтверждает изменение повторным чтением той же записи. Сценарии неподтверждённого и частичного изменения проверены через подставные операции. Для Windows-приёмки нужны реальные источники App Manager/SCM в отдельном профиле и просмотр больших сохранённых записей в WebView2.

## Storage Intelligence · контрольная точка

- A08-STO-005. Индекс ограничен 250 000 объектами, оценочным бюджетом 64 МиБ и глубиной 64. Предел даёт частичный снимок. Новый запуск для того же пути инвалидирует предыдущий индекс и UI. Регрессия `storage_index_budget_and_generation_are_bounded_independently`.
- A08-STO-007. Вложенный каталог открывается с удержанием цепочки и проверкой фактического родителя. Ошибка проверки исключает поддерево. `storage_subdirectory_requires_the_pinned_indices_parent` проверяет совпадение и несовпадение родительского дескриптора в синтетическом NTFS.
- A08-STO-010. Largest Files повторно использует ранжирование в пределах поколения и одинакового фильтра, имеет стабильный порядок при равных ключах и отклоняет устаревший запрос. Интерфейс и CSV явно отмечают частичный индекс. `largest_reuses_ranked_unicode_index_across_pages_and_abandons_cancelled_refresh` охватывает 10 500 строк, тайминг отмены на границе прохода и смену фильтра. Frontend-тест отбрасывает запоздалый IPC-ответ.

Принятые бюджеты требуют замеров поддерживаемых томов на Windows. Сроки вызовов файловой системы и сортировки могут зависеть от драйвера и носителя. Для нативной приёмки нужны синтетические NTFS-деревья с отказом доступа, вложенными reparse points, hardlinks и быстрым переключением поколений в WebView2.

## Итоговая проверка

| Проверка | Результат |
|---|---|
| Frontend | 72 из 72 тестов. TypeScript без ошибок. Production Vite собран во временный каталог. Предупреждение о чанке приложения 506,64 кБ. |
| Rust | 139 уникальных целевых тестов прошли, 141 успешное выполнение с учётом двух повторов на пересекающихся фильтрах. Два нативных сценария Diagnostic Engine остались открыты. |
| Rust статический анализ | Cargo fmt, cargo check --tests --locked, Clippy --all-targets --locked и git diff --check прошли. Clippy вывел 96 предупреждений в тестовой цели, из них 88 также в библиотеке. |
| Sidecar | Изолированная Release-сборка на .NET SDK 10.0.404 прошла с 0 предупреждений и 0 ошибок. Managed-fixture на подставных устройствах прошёл. |
| Зависимости и Git | Манифесты продукта и lock-файлы зависимостей сохранили прежние SHA-256. Ветка feat/aurora-2.1, HEAD 9c7c653, staged diff пуст. |

Выбор бинарных инструментов SDK проверен по хешу из метаданных релиза и Authenticode. Комплект собран вне репозитория. [Microsoft .NET 10](https://dotnet.microsoft.com/en-us/download/dotnet/10.0)

Пройдены доступные регрессии 08B.1 и 08B.2 для Sidecar, Scripts, Power Manager, Network Optimizer, Archive Creator, Drop, согласия на внешние пробы, очистки, отчётов и проверенного вывода. Ранее прерванные сценарии запуска сценариев, нативный Win32_PnPEntity/CIM и UI WebView2 остаются в матрице Windows-приёмки.

Первый тест экспорта телеметрии вызвал пользовательскую команду и создал синтетический CSV на рабочем столе. Время создания совпало с прогоном. Файл идентифицирован по SHA-256 и перенесён во временный каталог. Повторный тест использует собственную временную папку. Пользовательский экспорт публикует CSV с уникальным именем через проверенное сохранение без перезаписи.

## Остаток Phase 08A

Обработано **45 из 55**. Из них 42 исправления в коде с открытой нативной приёмкой и три ранее введённых ограничения. Повышенный Sidecar, создание RAR и замена существующего ZIP остаются ограничены.

Остаются A08-ENV-001, A08-RLS-001, A08-RLS-002, A08-RLS-003, A08-STO-008, A08-STO-009, A08-SYS-006, A08-TBX-001, A08-UX-001, A08-STO-006.

Исходная [контрольная копия](<C:/Users/q5947/Desktop/Nexus/aurora-phase08b3-prechange-2026-12-04-1e644370e359/manifest.json>), итоговые [хеши](<C:/Users/q5947/Desktop/Nexus/aurora-phase08b3-prechange-2026-12-04-1e644370e359/final/manifest.json>), [ограничения и нативные сценарии](aurora-2.1-release-checklist.md). Решение о составе выпуска остаётся на Phase 08B.5.
