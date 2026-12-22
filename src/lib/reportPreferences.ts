import type { AutoExport, OperationKind, ReportFormat } from "./auroraCore";

export const formats:readonly ReportFormat[]=["json","csv","html"];
export const reportKinds = [
  ["services_inventory","services","Инвентаризация служб"],
  ["services_tree","services","Зависимости службы"],
  ["services_events","services","Чтение событий SCM"],
  ["services_file","services","Проверка файла службы"],
  ["services_snapshot","services","Снимок служб"],
  ["services_export","services","Экспорт сведений о службах"],
  ["services_open","services","Открытие консоли служб"],
  ["apps_inventory","apps","Инвентаризация приложений"],
  ["apps_storage","apps","Измерение каталога приложения"],
  ["apps_security","apps","Проверка файла приложения"],
  ["apps_snapshot","apps","Снимок приложений"],
  ["apps_export","apps","Экспорт списка приложений"],
  ["apps_open","apps","Переход в интерфейс Windows"],
  ["network_interfaces","network","Локальный профиль IP"],
  ["network_ip","network","Публичный профиль IP и оператор"],
  ["network_dns","network","Запрос DNS"],
  ["network_tls","network","Проверка TLS-сертификата"],
  ["network_benchmark","network","Сравнение DNS-резолверов"],
  ["network_diagnostics","network","Диагностика подключения"],
  ["network_latency","network","Монитор задержки"],
  ["process_recording","processes","Запись нагрузки процессов"],
  ["process_export","processes","Экспорт измерений процессов"],
  ["system_diagnostics","diagnostics","Аппаратная диагностика"],
  ["hardware_report","diagnostics","Экспорт аппаратного отчёта"],
  ["hardware_ids","diagnostics","Чтение Hardware ID"],
  ["unified_diagnostics","diagnostics","Комплексная диагностика"],
  ["unified_report","diagnostics","Экспорт сводной диагностики"],
  ["network_export","network","Экспорт сетевой проверки"],
  ["storage_scan","storage","Сканирование накопителя"],
  ["storage_duplicates","storage","Поиск точных дубликатов"],
  ["storage_similar_images","storage","Поиск похожих изображений"],
  ["storage_insights","storage","Перепроверка пустой папки"],
  ["storage_compare","storage","Сравнение файлов"],
  ["storage_zip_inspect","storage","Чтение структуры ZIP"],
  ["storage_hash","storage","Вычисление SHA‑256"],
  ["toolbox_hash","toolbox","Хеширование локального файла"],
  ["storage_export","storage","Экспорт анализа файлов"],
  ["cleanup_execute","cleanup","Очистка подтверждённых файлов"],
  ["cleanup_components","cleanup","Анализ компонентов Windows"],
  ["cleanup_leftovers","cleanup","Проверка возможных остатков"],
  ["cleanup_open","cleanup","Открытие обслуживания Windows"],
  ["cleanup_preview","cleanup","Анализ центра очистки"],
  ["zip_create","scripts","Создание ZIP-архива"],
  ["polling_change","settings","Изменение частоты опроса"],
  ["polling_rollback","settings","Восстановление частоты опроса"],
] as const satisfies readonly (readonly [OperationKind,string,string])[];
const allKinds=reportKinds.map(([kind])=>kind);

export type ReportDraft={enabled:boolean;directory:string;format:ReportFormat;kinds:OperationKind[];maxFiles:number;maxMib:number};
export function reportDraft(existing:AutoExport|null):ReportDraft {
  return {enabled:!!existing,directory:existing?.directory??"",format:existing?.format??"json",
    kinds:existing?existing.kinds??[...allKinds]:["unified_diagnostics"],
    maxFiles:existing?.max_files??100,maxMib:existing?.max_total_mib??64};
}
export function reportSettings(draft:ReportDraft):AutoExport|null {
  if(!draft.enabled)return null;
  const kinds=[...new Set(draft.kinds)].filter(kind=>allKinds.includes(kind));
  if(!draft.directory.trim()||!kinds.length||!formats.includes(draft.format)||
    !Number.isInteger(draft.maxFiles)||draft.maxFiles<1||draft.maxFiles>500||
    !Number.isInteger(draft.maxMib)||draft.maxMib<1||draft.maxMib>256)
    throw new Error("Укажите папку, типы операций и лимиты в допустимом диапазоне.");
  return {directory:draft.directory,format:draft.format,kinds,max_files:draft.maxFiles,max_total_mib:draft.maxMib};
}
