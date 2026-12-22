# AURORA 2.1 · Phase 08B.1

Контрольная точка от 4 декабря 2026 г. Ветка `feat/aurora-2.1`, HEAD `9c7c653ae678d48eb4ede605d1099836b35fe318`. Сверены 274 SHA-256 из Phase 08A, расхождений 0. Внешняя копия `../aurora-phase08b1-prechange-2026-12-04-73a91b67c3e7` содержит 418 проверенных файлов, сохранённые статус Git, индекс и рабочую разницу. Удалённый tracked-файл отражён как отсутствующий.

## Итог по группам

Девять находок исправлены в коде, ожидают нативной приёмки. Одна находка смягчена ограничением повышенного режима. Открытых находок текущего этапа без изменений нет.

| ID | Приоритет | Исправление | Регрессия | Статус | Остаточный риск |
|---|---|---|---|---|---|
| A08-IPC-001 | P2 | Раздельные capability и явные списки команд. Скрытие трея ограничено его собственным окном. | Матрица Tauri и контракты команд | Fixed in Code — Native Verification Pending | Нативная проверка доступа WebView2 main/tray, восстановления окна и событий. |
| A08-SYS-003 | P1 | Обычный запуск отклоняется при повышенном или неизвестном токене AURORA. Выбранный повышенный режим проходит отдельный существующий путь. | scripts_require_the_selected_token_mode | Fixed in Code — Native Verification Pending | Матрица токенов Windows и штатного отказа UAC на безопасных фикстурах. |
| A08-SYS-007 | P2 | Обычный и повышенный запуск PowerShell используют действующую политику Windows. | Проверка флагов трёх путей запуска | Fixed in Code — Native Verification Pending | Реальное сообщение о запрете в окружении с активной политикой Windows. |
| A08-SYS-008 | P2 | Предельный срок процесса и отдельное окно чтения после выхода. Job Object завершает присоединённые процессы. Неполный результат отмечается. | output_cap_and_unclosed_pipe_report_partial_output | Fixed in Code — Native Verification Pending | Нативно подтвердить вложенные процессы, завершение вне Job при сбое присоединения, явные ограничения совместимости Job и пайпов. |
| A08-HW-001 | P1 | Встроенное повышение AURORA отключено для currentUser-поставки с неподтверждённым происхождением. Sidecar блокируется в повышенном экземпляре и при неизвестном токене. | hwmon_denies_elevated_and_unknown_tokens | Mitigated | Проверить штатный Sidecar с обычным токеном, PawnIO AccessDenied и NVMe Composite. Повышенный режим требует доказуемых подписей, доверия к библиотекам и ACL всего пакета. |
| A08-SYS-004 | P1 | Время определяет счётчик, а владение — подтверждённый процесс. Worker и отмена согласуют передачу действия под общей блокировкой. | power_timer_keeps_ownership_across_clock_jumps_and_instances плюс проверка завершённого таймера | Fixed in Code — Native Verification Pending | Подтвердить совместимость дескрипторов блокировки и IPC PowerShell на безвредном worker, включая границу срабатывания. |
| A08-SYS-009 | P1 | Межпроцессная блокировка, перечитывание состояния, атомарная запись до активации worker и сохранение доказательства при ошибке отмены. | power_timer_never_arms_when_publication_fails, конкурентная блокировка и lifecycle | Fixed in Code — Native Verification Pending | Проверить отдельные процессы Windows и восстановление после аварии. Смешанный запуск прежней версии не участвовал в тесте. |
| A08-NET-010 | P1 | Резервные копии из APPDATA не читаются. Защищённый журнал v2 проверяет ACL, строго допустимые поля, GUID/PnP/MAC и ожидаемое состояние сети. | network_optimizer_rejects_legacy_and_conflict_before_mutation и network_journal_acl_rejects_untrusted_mutation_permissions | Fixed in Code — Native Verification Pending | Проверить фактические ACL системного журнала, особенности физических драйверов и управляемых политик на изолированном стенде. |
| A08-NET-011 | P2 | Запись системного журнала выполняется одной проверяемой транзакцией без запасной записи. При закрытии частичного результата закрепляется только подтверждённое состояние. | network_optimizer_failed_save_preserves_previous_journal | Fixed in Code — Native Verification Pending | Подтвердить KTM на чистой Windows и реакцию на сбой коммита с ранее сохранённым журналом. |
| A08-NET-012 | P2 | PowerShell получает предел 20 секунд и 1 МиБ на поток. Таймаут, усечённый ответ и ненулевой код считаются отказом. | network_optimizer_rejects_timeout_and_incomplete_output | Fixed in Code — Native Verification Pending | Проверить нативное завершение PowerShell, включая неподтверждённую запись и частичный вывод. |

## Реализация и границы

- IPC. В скомпилированном манифесте Tauri присутствует APP ACL. У tray пять команд, чтение видимости и подписки. Системные действия выделены в разрешение main. Скрытие трея целится в фиксированное окно на стороне Rust. Восемь прежних регистраций без вызовов из frontend отсутствуют в allowlist. [Tauri capabilities](https://v2.tauri.app/security/capabilities/)
- Hardware Sidecar. Проверены конфигурация currentUser, расположение Sidecar в соседнем каталоге и загрузка self-contained библиотек. Происхождение и право записи в повышенный комплект этой поставки не подтверждены. Запрос встроенного повышения и запуск Sidecar с повышенным или неизвестным токеном отклоняются. Путь обычного мониторинга, PawnIO AccessDenied и выбор источников Composite остались прежними.
- Power Manager. Windows worker до активации ожидает сигнал из stdin. При ошибке сохранения или завершении приложения до активации ожидающий worker получает EOF. Перед передачей действия worker получает ту же файловую блокировку, которой пользуется менеджер. Неопределённый прежний таймер сохраняется в журнале, конфликтующие действия отклоняются.
- Network Optimizer. Системный журнал HKLM проверяет владельца и ACL, принимает только версию 2 и ограниченный перечень параметров. Запись подтверждается в транзакции с повторным чтением перед коммитом. Перед изменением Ethernet проверяются GUID/PnP/MAC и текущее значение, после изменения проверяется ответ драйвера и сохраняется реально полученное значение. Прежние пользовательские резервные копии остаются на месте. [Транзакции реестра Windows](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regcreatekeytransactedw)

## Проверки итогового кода

| Проверка | Результат |
|---|---|
| Frontend tests | 68 прошли, включая матрицу IPC и проверки параметров PowerShell |
| TypeScript и Vite production | Успешно, сборка во временном каталоге |
| Cargo fmt и cargo check --tests --locked --offline | Успешно |
| Целевые Rust-тесты | 14 прошли. Из них 4 Power Manager, 6 Network Optimizer, 1 ACL журнала, 1 режим Scripts, 1 ограничение вывода, 1 Sidecar |
| Clippy --all-targets --locked --offline | Успешно с предупреждениями, 97 в тестовом таргете с 91 дубликатом |
| Git diff --check | Успешно |
| Нативный WebView2, Windows worker, фактический ACL HKLM и Sidecar | Открыто, нативные сценарии с изменением системы не запускались |

Использован актуальный тестовый EXE. Два исторически прерванных сценария запуска скриптов и ранее заблокированные бинарники в целевой прогон не включались. Тесты Power Manager используют mock worker и виртуальные часы. Тесты Network Optimizer используют mock backend и каталог теста, включая отказ замены занятого файла.

## Файлы и Git

- `src-tauri/{Cargo.toml,tauri.conf.json,capabilities/default.json,capabilities/tray.json,permissions/window-roles.toml}`
- `src-tauri/src/{lib.rs,bounded_process.rs,windows_host.rs,scripts.rs,scripts_elevated.ps1,power_manager.rs,network_journal.rs,net_optimizer.rs}`
- `src/{components/TrayHud.tsx,hooks/usePowerTimer.ts}` и `tests/systemSafetyPolicy.test.ts`
- `docs/aurora-2.1-roadmap.md`, `docs/audit/aurora-2.1-release-checklist.md`, `docs/audit/aurora-2.1-stabilization-plan.md`, `docs/audit/aurora-2.1-remediation.json` и текущий отчёт.

Новых зависимостей нет. В существующем пакете Windows включён Job Objects. Cargo.lock и npm lock-файл сохранены. Индекс Git пуст, изменения Phase 00–07 сохранены. Исторические отчёт и реестр Phase 08A сохранены.

## Точка продолжения

Для отдельного старта Phase 08B.2 локальная техническая база готова. Нативные пункты таблицы и [релизный чек-лист](aurora-2.1-release-checklist.md) остаются обязательными. Для нативного подтверждения нужен изолированный Windows x64 с активной защитой, проверенным артефактом и безопасными fixtures. Вердикт **Release Blocked** сохраняется.
