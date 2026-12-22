# AURORA 2.1 · Накопленная сверка 55 находок

**Stabilization Status** — все 55 записей обработаны. 50 исправлены на уровне кода, 4 смягчены, A08-ENV-001 заблокирована. Verified Fixed — 0, Accepted Limitation — 0, Open — 0.

**Release Status — Release Blocked.** Нативный стенд, подтверждённые подписи, удалённый CI, лицензии и фактический пакет остаются обязательными условиями.

Сверка объединяет исходные данные Phase 08A и накопленные результаты по точному ID. Все 51 исторических записи сохранены в реестре без изменений значений. Для каждой строки реестр содержит изменения, доказательство, результат и требование нативной проверки, а исходный аудит — полное описание, приоритет и релизное условие. [Исходные данные](aurora-2.1-findings.json) · [Результаты](aurora-2.1-remediation.json)

| ID | Приоритет 08A | Исходная проблема | Условие 08A | Фактический статус | Регрессия или свидетельство |
|---|---|---|---|---|---|
| A08-CLN-001 | P2 | File Inspector отбрасывает идентичность объекта снимка | Обязательное | Код, нативная приёмка открыта | cleanup_inspector_refuses_replaced_object |
| A08-CLN-002 | P2 | Неполный поиск профилей браузеров отображается как полный | По заявленной функции | Код, нативная приёмка открыта | browser_discovery_distinguishes_empty_excluded_capped_and_cancelled |
| A08-CLN-003 | P2 | App Leftovers смешивает поколения инвентаря приложений | По заявленной функции | Код, нативная приёмка открыта | cleanup_keeps_captured_inventory_after_refresh |
| A08-CLN-004 | P3 | Неполный ответ CIM способен отображаться как полный список | Вне самостоятельного допуска | Код, нативная приёмка открыта | optional_features_keep_unicode_and_propagate_dropped_rows |
| A08-COR-001 | P2 | Запись History может превысить лимит его собственного чтения | Вне самостоятельного допуска | Код, нативная приёмка открыта | history_size_boundary_preserves_existing_data_on_failed_save; operation_exposes_history_save_failure_without_overwriting_primary_failure |
| A08-COR-002 | P2 | Назначение экспорта не привязано к проверенному каталогу | Обязательное | Код, нативная приёмка открыта | automatic_reports_are_filtered_redacted_and_bounded, report_formats_do_not_overwrite_without_confirmation |
| A08-COR-003 | P2 | Временная ошибка History сохраняется до перезапуска | Вне самостоятельного допуска | Код, нативная приёмка открыта | history_retries_busy_profile_and_preserves_future_schema; accepted_cancellation_at_completion_records_partial_only_when_work_exists |
| A08-DIA-001 | P2 | Quick PnP объявляет полным неполное наблюдение | Вне самостоятельного допуска | Код, нативная приёмка открыта | pnp_preserves_observed_failures_and_marks_unseen_coverage |
| A08-DIA-002 | P2 | Кеши приложений и автозагрузки получают текущее время проверки | Вне самостоятельного допуска | Код, нативная приёмка открыта | cached_observations_keep_the_original_time_and_mark_staleness |
| A08-DIA-003 | P2 | Верхняя граница выполнения из реестра не применяется движком | Вне самостоятельного допуска | Код, нативная приёмка открыта | provider_deadline_returns_without_waiting_for_a_blocked_provider; execution_continues_past_timeout_and_retains_partial_after_cancel |
| A08-DIA-004 | P2 | Сравнение DIMM опирается на порядок перечисления | Вне самостоятельного допуска | Код, нативная приёмка открыта | dimm_comparison_keys_are_stable_under_reordering; missing_check_is_only_a_coverage_change |
| A08-DIA-005 | P3 | Таймаут HVCI/VBS отображается как обычная недоступность | Вне самостоятельного допуска | Код, нативная приёмка открыта | platform_security_provider_timeout_remains_timed_out |
| A08-ENV-001 | P1 | Нативная приёмка Windows | Обязательное | Заблокировано | Сопоставление старых хешей, метаданных, событий WinEvent и Defender. WIN-01 и WIN-02 остаются обязательными. |
| A08-HW-001 | P1 | доверие к исполняемым компонентам Hardware Sidecar | Обязательное | Смягчено | hwmon_denies_elevated_and_unknown_tokens |
| A08-HW-002 | P1 | устаревшая телеметрия после автостарта | Обязательное | Код, нативная приёмка открыта | hwmon_generation_rejects_old_cache_replay_and_closed_stream; hardware_export_distinguishes_missing_cpu_from_measured_zero |
| A08-HW-003 | P2 | размер сообщения и свежесть протокола | Вне самостоятельного допуска | Код, нативная приёмка открыта | accepts_boundary_and_rejects_oversize_and_truncation; hwmon_accepts_partial_snapshots_but_requires_a_valid_handshake |
| A08-HW-004 | P2 | свежесть отдельных измерений после ошибок устройств | По заявленной функции | Код, нативная приёмка открыта | HwmonFixtures; hwmon_generation_rejects_old_cache_replay_and_closed_stream |
| A08-HW-005 | P2 | обработка завершения при отказе принудительной остановки | По заявленной функции | Код, нативная приёмка открыта | stop_bounds_wait_when_kill_is_denied_or_exit_is_unconfirmed |
| A08-IPC-001 | P2 | Разделение возможностей окон | Обязательное | Код, нативная приёмка открыта | Матрица Tauri и контракты команд |
| A08-NET-001 | P1 | Лимит загрузки Drop расходится с опубликованными файлами | Обязательное | Код, нативная приёмка открыта | drop_quota_accounts_published_parts_and_releases_unused_capacity и drop_cancelled_reservations_release_the_exact_amount, drop_multipart_reply_reports_partial_after_one_published_file |
| A08-NET-002 | P1 | Публикация и очистка Drop не гарантируют сохранность других файлов | Обязательное | Код, нативная приёмка открыта | publication_conflict_preserves_existing_object_and_removes_only_staging и проверка дублирующихся имён |
| A08-NET-003 | P1 | Принятый текст Drop автоматически сохраняется и копируется | Обязательное | Код, нативная приёмка открыта | drop_text_memory_is_bounded_and_legacy_file_untouched и UI-политика Drop |
| A08-NET-004 | P2 | Недопустимая граница строки вызывает панику HTTP-обработчика Drop | Обязательное | Код, нативная приёмка открыта | drop_headers_validate_utf8_and_reject_ambiguous_framing |
| A08-NET-005 | P2 | Передача Drop удерживает обработчики без общего дедлайна | Вне самостоятельного допуска | Код, нативная приёмка открыта | drop_absolute_deadline_applies_even_when_transport_delivers_bytes |
| A08-NET-006 | P2 | SSL Inspector удерживает прежний набор корней до перезапуска | Вне самостоятельного допуска | Код, нативная приёмка открыта | reloads_trust_store_on_each_inspection_and_recovers_after_failure |
| A08-NET-007 | P2 | Отсутствие default route даёт ложный критический вывод | Вне самостоятельного допуска | Код, нативная приёмка открыта | missing_default_route_with_independent_success_is_not_critical; route_sampling_preserves_zero_and_keeps_failed_methods_separate |
| A08-NET-008 | P3 | Лимит multipart-заголовка применяется непоследовательно | Вне самостоятельного допуска | Код, нативная приёмка открыта | drop_multipart_header_limit_checks_delimiter_offset |
| A08-NET-009 | P1 | Обычный сбор метрик автоматически запускает внешние пробы | Обязательное | Код, нативная приёмка открыта | route_probe_consent_and_rate_limit_gate_mock_transport и тест UI opt-in |
| A08-NET-010 | P1 | Административное восстановление не доказывает доверие к резервному состоянию | Обязательное | Код, нативная приёмка открыта | network_optimizer_rejects_legacy_and_conflict_before_mutation и network_journal_acl_rejects_untrusted_mutation_permissions |
| A08-NET-011 | P2 | сохранение состояния отката Network Optimizer | Обязательное | Код, нативная приёмка открыта | network_optimizer_failed_save_preserves_previous_journal |
| A08-NET-012 | P2 | границы фоновой задачи Network Optimizer | Вне самостоятельного допуска | Код, нативная приёмка открыта | network_optimizer_rejects_timeout_and_incomplete_output |
| A08-RLS-001 | P1 | Идентичность релиза | Обязательное | Код, нативная приёмка открыта | npm run release:check, структура профиля, история схемы, автоэкспорт, версии PE Sidecar. |
| A08-RLS-002 | P2 | CI ветки релиза | Обязательное | Код, нативная приёмка открыта | Локальный разбор GitHub YAML, соответствие push/PR фильтров, read-only permissions и команды build. |
| A08-RLS-003 | P2 | Чистота ресурсов упаковки | Обязательное | Код, нативная приёмка открыта | Sidecar staging rejects missing or unexpected files before packaging; сверка чистой публикации и frontend dist. |
| A08-STO-001 | P1 | Создание архива перезаписывает существующий файл без согласия | Обязательное | Смягчено | archive_refuses_existing_target_after_compression |
| A08-STO-002 | P1 | ZIP не связывает открываемые файлы с проверенными исходными объектами | Обязательное | Код, нативная приёмка открыта | archive_rejects_changed_selection_and_bounded_walk_reports_partial |
| A08-STO-003 | P2 | Предварительный расчет архивирования не ограничивает тяжелую работу | Вне самостоятельного допуска | Код, нативная приёмка открыта | archive_rejects_changed_selection_and_bounded_walk_reports_partial и zip_prechecks_limits_and_cancels_during_directory_traversal |
| A08-STO-004 | P2 | RAR выполняется вне AURORA Core и публикуется без согласования отмены | По заявленной функции | Смягчено | archive_rar_restriction_has_a_core_operation_kind |
| A08-STO-005 | P2 | Storage Analyzer сохраняет весь индекс без лимита объектов и размера | По заявленной функции | Код, нативная приёмка открыта | storage_index_budget_and_generation_are_bounded_independently; storage_scans_unicode_hardlinks_as_distinct_logical_entries |
| A08-STO-006 | Improvement | Первое чтение файла проверяет размер и время, но не ID объекта из индекса | Вне самостоятельного допуска | Смягчено | index_metadata_match_and_physical_identity_have_distinct_guarantees |
| A08-STO-007 | P2 | Защита вложенных каталогов сканирования основана на раздельной проверке пути | Обязательное | Код, нативная приёмка открыта | storage_subdirectory_requires_the_pinned_indices_parent; storage_scans_unicode_hardlinks_as_distinct_logical_entries |
| A08-STO-008 | P2 | Text Compare показывает различие при совпадении с выбранными правилами | По заявленной функции | Код, нативная приёмка открыта | normalized_equivalence_is_independent_of_byte_equality_and_diff_rendering |
| A08-STO-009 | P2 | ZIP Inspector пропускает часть расхождений локального и центрального заголовков | По заявленной функции | Код, нативная приёмка открыта | zip_header_checks_methods_flags_and_streamed_or_zip64_sizes |
| A08-STO-010 | P2 | Largest Files повторно собирает все совпадения при любой странице | По заявленной функции | Код, нативная приёмка открыта | largest_reuses_ranked_unicode_index_across_pages_and_abandons_cancelled_refresh; a page from a superseded scan or filter cannot replace the latest IPC response |
| A08-SYS-001 | P2 | Покрытие снимков приложений | Вне самостоятельного допуска | Код, нативная приёмка открыта | snapshot_reports_disappearance_without_inventing_uninstall_and_compares_versions |
| A08-SYS-002 | P2 | Сравнение текущего и кешированного состояния службы | Вне самостоятельного допуска | Код, нативная приёмка открыта | runtime_is_distinct_from_config_and_rollback_is_unavailable; startup_reports_unconfirmed_and_partial_mutations_without_claiming_success |
| A08-SYS-003 | P1 | Запуск без выбранного повышения наследует административный токен | Обязательное | Код, нативная приёмка открыта | scripts_require_the_selected_token_mode |
| A08-SYS-004 | P1 | Потеря управления таймером при скачке системного времени | Обязательное | Код, нативная приёмка открыта | power_timer_keeps_ownership_across_clock_jumps_and_instances плюс проверка завершённого таймера |
| A08-SYS-005 | P2 | Повторное чтение и агрегация записи на каждую страницу | Вне самостоятельного допуска | Код, нативная приёмка открыта | recorded_overview_loads_once_per_revision_and_changes_page_safely |
| A08-SYS-006 | P2 | Частичное включение автозагрузки выдаётся за общий отказ | Вне самостоятельного допуска | Код, нативная приёмка открыта | startup_reports_unconfirmed_and_partial_mutations_without_claiming_success |
| A08-SYS-007 | P2 | Параметр запуска PowerShell меняет режим проверки сценариев | Вне самостоятельного допуска | Код, нативная приёмка открыта | Проверка флагов трёх путей запуска |
| A08-SYS-008 | P2 | Чтение вывода в обычном запуске не имеет собственного срока ожидания | Вне самостоятельного допуска | Код, нативная приёмка открыта | output_cap_and_unclosed_pipe_report_partial_output |
| A08-SYS-009 | P1 | Состояние таймера не согласуется между экземплярами приложения | Обязательное | Код, нативная приёмка открыта | power_timer_never_arms_when_publication_fails, конкурентная блокировка и lifecycle |
| A08-TBX-001 | P3 | QR vCard | Вне самостоятельного допуска | Код, нативная приёмка открыта | vCard validates single contact fields and preserves Unicode names; write_qr_fixture |
| A08-UX-001 | P3 | Обновление History после временной ошибки | Вне самостоятельного допуска | Код, нативная приёмка открыта | tests/qa/phase08b4-browser.mjs, History failure and refresh |

[Phase 08B.5](phase-08b-5-report.md) · [Нативная матрица](aurora-2.1-native-acceptance-matrix.md) · [Предлагаемый состав](aurora-2.1-release-scope.md)
