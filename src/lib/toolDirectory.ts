import type { Tab } from "../components/shell/navigation";
import type { DiagnosticArea } from "./systemDiagnostics";

export interface DestinationPanes {
  toolbox:string;
  diagnostics:DiagnosticArea|"quick"|"full"|"custom";
  network:"ip"|"dns"|"tls"|"benchmark"|"quality"|"latency"|"sockets";
  storage:"duplicates"|"similar"|"compare"|"insights";
  processes:"processes"|"background"|"recordings";
  settings:"appearance"|"reports";
}
export type Destination = {
  [T in keyof DestinationPanes]:{tab:T;pane:DestinationPanes[T]}
}[keyof DestinationPanes] | {tab:Tab;pane?:never};

export interface Tool {
  id: string;
  title: string;
  destination: Destination;
  keywords: string;
  purpose: string;
  source: string;
  interpretation: string;
  permissions: string;
  limits: string;
  impact: string;
  export: string;
  related: readonly string[];
}
type Details = Pick<Tool,"permissions"|"limits"|"impact"|"export"|"related">;
function tool(id:string,title:string,destination:Destination,keywords:string,purpose:string,source:string,interpretation:string,details:Partial<Details>={}):Tool {
  return {id,title,destination,keywords,purpose,source,interpretation,
    permissions:"Обычный доступ Windows. Защищённые сведения могут быть недоступны.",
    limits:"Доступность зависит от источника и выбранного объекта.",
    impact:"Переход открывает экран. Операции запускаются отдельными элементами управления.",
    export:"Используйте действие экспорта на экране, если оно доступно.",related:[],...details};
}
const local = {permissions:"Не требует прав администратора.",limits:"Обрабатывает введённые данные локально.",impact:"Меняет только содержимое формы.",export:"Результат можно скопировать или сохранить, если инструмент поддерживает сохранение."};
const toolbox = [
  ["password","Генератор паролей","password пароль passphrase","Задайте длину и набор символов для нового пароля."],
  ["url","Разбор URL","url адрес uri query кодирование","Проверьте части URL и параметры запроса."],
  ["hash","Хеширование","hash хеш sha checksum контрольная сумма","Сверьте контрольную сумму текста или файла."],
  ["json","Форматирование JSON","json форматирование валидатор","Отформатируйте или проверьте JSON."],
  ["json_compare","Сравнение JSON","diff json сравнить объект","Найдите добавленные, удалённые и изменённые поля."],
  ["text_compare","Сравнение текста","diff compare сравнить строки","Найдите строки, изменившиеся между двумя версиями."],
  ["text","Обработка текста","text строки регистр сортировка","Преобразуйте текст по выбранному правилу."],
  ["base64","Base64","base64 кодирование декодирование","Преобразуйте текст между Base64 и обычным представлением."],
  ["hex","Hex и двоичные данные","hex binary bytes байты","Просмотрите байты в шестнадцатеричном или двоичном виде."],
  ["timestamp","Преобразование времени","unix timestamp epoch время дата","Преобразуйте Unix-время в читаемую дату и обратно."],
  ["qr","QR-код","qr qrcode куар штрихкод barcode","Создайте QR-код из введённого текста."],
  ["uuid","UUID и GUID","uuid guid идентификатор","Создайте идентификатор и проверьте его формат."],
] as const;
export const tools: readonly Tool[] = [
  tool("diagnostics.quick","Быстрая диагностика",{tab:"diagnostics",pane:"quick"},"quick health confidence диагностика проверка компьютера пк computer","Оцените основные признаки проблем.","Снимок Windows и диагностические источники AURORA.","Проверьте важность, уверенность и время каждого вывода.",{related:["diagnostics.full","hardware.smart"]}),
  tool("diagnostics.full","Полная диагностика",{tab:"diagnostics",pane:"full"},"full отчёт здоровье","Просмотрите полный план системных проверок.","Источники Windows, устройств и локальных журналов.","Проверьте объём проверки и результат каждого шага."),
  tool("diagnostics.custom","Выборочная диагностика",{tab:"diagnostics",pane:"custom"},"custom план checks","Выберите нужные проверки перед запуском.","Включённые сборщики диагностики.","Выводы охватывают только выбранные проверки."),
  tool("hardware.cpu","Температура процессора",{tab:"hardware"},"cpu load sensors температура процессора датчики","Просмотрите нагрузку и температуру процессора.","Windows и аппаратные датчики мониторинга.","Сравнивайте значения одного датчика при сопоставимой нагрузке.",{related:["diagnostics.quick"]}),
  tool("dashboard.overview","Обзор телеметрии",{tab:"dashboard"},"dashboard обзор telemetry процессор память gpu","Сопоставьте загрузку CPU и RAM, состояние датчиков, свободное место и сетевую активность.","Текущая телеметрия AURORA и накопленная история замеров.","Проверьте свежесть замеров и единицы измерения.",{export:"Подробнее о данных и выводах можно узнать в соответствующем модуле.",related:["hardware.cpu","diagnostics.quick"]}),
  tool("startup.entries","Автозагрузка Windows",{tab:"startup"},"startup autorun автозапуск автозагрузка","Просмотрите записи автозагрузки и проверьте проблемные пути.","Источники автозагрузки Windows.","Сверьте источник записи и наличие целевого файла.",{impact:"Изменения записей выполняются явно на этом экране."}),
  tool("power.timer","Таймер питания",{tab:"power"},"power timer сон выключение перезагрузка питание","Настройте отложенное действие с питанием.","Данные локального таймера и Windows.","Перед подтверждением сверьте действие и срок.",{impact:"Подтверждённая команда питания влияет на текущий сеанс Windows."}),
  tool("scripts.archive","Скрипты и архивы",{tab:"scripts"},"scripts archive zip rar скрипт архив архиватор","Перейдите к существующему рабочему экрану скриптов и архивов.","Выбранные локальные файлы и возможности архиватора.","Перед запуском проверьте входные файлы, путь вывода и выбранное действие.",{impact:"Создание архива пишет в выбранное место. Скрипты запускаются явно из своего интерфейса.",related:["storage.compare"]}),
  tool("drop.transfer","Передача через AURORA Drop",{tab:"drop"},"drop transfer файлы телефон локальная сеть","Откройте приём файлов и текста по локальной сети.","Текущий сеанс приёма AURORA Drop.","Проверьте активный сеанс, лимит и получателя.",{impact:"Сеанс приёма управляется явными кнопками экрана."}),
  tool("operations.center","Ход операций",{tab:"operations"},"operations очередь задачи прогресс отмена","Проверьте активные операции и результаты текущего сеанса.","Локальный менеджер операций AURORA.","Процент доступен для измеримого этапа. Статус отмены зависит от этапа.",{related:["history.reports"]}),
  tool("history.reports","История и ручные отчёты",{tab:"history"},"history report manager история хронология отчет экспорт","Найдите завершённую операцию или подготовьте локальный отчёт.","Локальная история AURORA Core.","Проверьте статус и тип операции. При наличии доступны подробности и предпросмотр восстановления.",{export:"Выбранные сводки можно экспортировать в JSON, CSV или HTML.",related:["settings.reports","operations.center"]}),
  tool("storage.cleanup","Центр очистки",{tab:"cleanup"},"cleanup очистка windows файлы","Просмотрите результаты анализа и отметьте нужные объекты.","Файловые данные и категории Центра очистки.","Проверяйте список перед подтверждением.",{permissions:"Для системных категорий могут потребоваться права администратора.",impact:"Удаление подтверждённых файлов может быть необратимым.",export:"Результат операции доступен в истории."}),
  tool("services.windows","Управление службами",{tab:"services"},"services scm windows службы start stop","Просмотрите состояние и зависимости служб.","Диспетчер управления службами Windows.","Проверьте зависимости и текущее состояние службы.",{permissions:"Управление некоторыми службами требует повышенных прав.",impact:"Открывает экран чтения. Штатные действия Windows могут изменить состояние службы.",export:"Список и снимки доступны через экспорт модуля."}),
  tool("hardware.smart","SMART и NVMe",{tab:"diagnostics",pane:"storage"},"smart nvme composite ssd диск здоровье wear","Оцените состояние и температуру накопителя.","SMART, NVMe и Windows Storage.","Проверяйте доступность и единицы показателей.",{related:["storage.insights","diagnostics.quick"]}),
  tool("hardware.pcie","PCIe и Resizable BAR",{tab:"diagnostics",pane:"graphics"},"pcie link lanes rebar bar шина линии","Сверьте доступные параметры шины.","Свойства устройств Windows и доступная телеметрия.","Скорость связи может меняться при смене нагрузки."),
  tool("hardware.bios","BIOS и материнская плата",{tab:"diagnostics",pane:"firmware"},"bios uefi смбиос smbios motherboard firmware xmp","Уточните модель платы, версию BIOS и сведения о загрузке.","Инвентаризация Windows и SMBIOS.","Часть полей зависит от полноты данных прошивки."),
  tool("hardware.ram","Память и XMP",{tab:"diagnostics",pane:"memory"},"xmp expo ram память ddr","Сверьте конфигурацию установленных модулей памяти.","Windows и SMBIOS.","Сопоставьте настроенную скорость и доступные сведения о профилях."),
  tool("process.background","Фоновые процессы",{tab:"processes",pane:"background"},"background фон working set private memory","Найдите фоновые потребители ресурсов.","Снимок процессов Windows.","Доступные счётчики и свежесть зависят от процесса."),
  tool("process.recordings","Записи ресурсов процессов",{tab:"processes",pane:"recordings"},"history recording resource cpu io график история","Откройте записи нагрузки и истории процессов.","Локальные измерения AURORA и счётчики Windows.","Читайте диапазон времени, частоту обновления и пропуски."),
  tool("network.dns","DNS Intelligence",{tab:"network",pane:"dns"},"dns домен resolver latency nslookup","Сравните ответы и время разрешения имени.","Локальная конфигурация и ответы DNS.","Сравнивайте измерения при сопоставимых условиях.",{related:["network.tls","network.quality"],export:"Явный локальный CSV с показанными DNS-записями."}),
  tool("network.tls","Сертификаты TLS",{tab:"network",pane:"tls"},"ssl tls certificate https сертификат","Проверьте свойства сертификата сайта.","Сведения о TLS-соединении и сертификат цепочки.","Учитывайте имя сервера, срок действия и доверие цепочки.",{export:"Явный локальный CSV после проверки.",related:["network.dns"]}),
  tool("network.ip","Информация об IP",{tab:"network",pane:"ip"},"ip whois адрес intelligence","Посмотрите сетевые сведения об адресе.","Локальные и разрешённые источники сетевого модуля.","Детали зависят от доступности источника."),
  tool("network.benchmark","Сравнение DNS-резолверов",{tab:"network",pane:"benchmark"},"dns benchmark resolver время отклика","Сравните время ответа и успешность запросов нескольких DNS-резолверов.","Ответы выбранных DNS-серверов.","Учитывайте таймауты, IPv4 или IPv6 и влияние кеша.",{export:"JSON, CSV и HTML после проверки.",impact:"После запуска тестовые имена отправляются выбранным резолверам.",related:["network.dns","network.quality"]}),
  tool("network.quality","Качество соединения",{tab:"network",pane:"quality"},"quality packet loss p95 jitter потери","Оцените задержку и потери на серии измерений.","Выборка измерений сетевого модуля.","Сравнивайте результаты при одинаковой цели и размере выборки."),
  tool("network.latency","Анализ задержки",{tab:"network",pane:"latency"},"ping rtt p95 latency задержка","Просмотрите распределение задержки.","Измерения сетевого модуля.","Медиана и P95 описывают разные части распределения."),
  tool("network.sockets","Сетевые соединения",{tab:"network",pane:"sockets"},"ports connections tcp udp сокеты порт","Просмотрите локальные подключения.","Сетевые таблицы Windows.","Учитывайте состояние TCP, момент снимка и владельца сокета."),
  tool("storage.duplicates","Дубликаты файлов",{tab:"storage",pane:"duplicates"},"duplicate дубликаты одинаковые файлы hash storage накопители","Откройте поиск дубликатов в результатах сканирования.","Текущий снимок дерева файлов.","Некоторые папки могут быть недоступны. Учитывайте охват и жёсткие ссылки."),
  tool("storage.similar","Похожие файлы",{tab:"storage",pane:"similar"},"similar похожие файлы","Откройте анализ похожих файлов.","Текущий снимок дерева файлов.","Проверьте основание совпадения перед действиями с файлами."),
  tool("storage.compare","Сравнение файлов",{tab:"storage",pane:"compare"},"compare file diff сравнить файл","Сопоставьте два выбранных файла.","Выбранные локальные файлы.","Точность зависит от способа сравнения."),
  tool("storage.insights","Размеры и охват сканирования",{tab:"storage",pane:"insights"},"coverage scan hard links logical allocated размеры охват","Изучите размеры, расширения и охват сканирования.","Снимок дерева файлов и статистика сканера.","Пропуски влияют на итоговый размер. Учитывайте разницу логического и выделенного размера.",{related:["storage.duplicates","hardware.smart"]}),
  tool("apps.signature","Подписи приложений",{tab:"apps"},"signature authenticode цифровая подпись издатель","Проверьте сведения об издателе в карточке приложения.","Authenticode и сведения о локальном файле.","Сверьте статус проверки, издателя и доступность файла."),
  tool("settings.appearance","Оформление",{tab:"settings",pane:"appearance"},"theme appearance accent arctic тема акцент анимации","Выберите тему, акцент, плотность и анимации.","Локальный профиль AURORA.","Изменения применяются сразу.",local),
  tool("settings.reports","Автоэкспорт отчётов",{tab:"settings",pane:"reports"},"report export автоматический отчёт json csv html","Настройте сохранение сводок завершённых операций.","Report Manager и история операций.","Сверяйте папку, фильтры, лимиты и последний результат.",{related:["settings.appearance"]}),
  ...toolbox.map(([id,title,keywords,purpose])=>tool("toolbox."+id,title,{tab:"toolbox",pane:id},keywords,purpose,
    "Локальный инструмент AURORA",purpose,{
      ...local,
      export:id==="password"?"Пароль можно явно скопировать. Сохранение файла недоступно в генераторе.":
        id==="qr"?"PNG и SVG в выбранную папку.":"Копирование и сохранение доступны там, где показаны соответствующие кнопки.",
    })),
];

export function searchTools<T extends Pick<Tool,"title"|"keywords"|"purpose">>(entries:readonly T[], query:string):T[] {
  const normalize=(text:string)=>text.toLocaleLowerCase("ru").replace(/ё/g,"е");
  const words=normalize(query.trim()).split(/\s+/).filter(word=>word&&!/^(найти|проверить|открыть|показать|сравнить|find|check|open)$/.test(word));
  if(!words.length)return [...entries];
  const score=(entry:T)=>{
    const title=normalize(entry.title), terms=normalize(entry.keywords), description=normalize(entry.purpose);
    return words.reduce((total,word)=>total<0?-1:title.startsWith(word)?total+7:title.includes(word)?total+5:terms.includes(word)?total+3:description.includes(word)?total+1:-1,0);
  };
  return entries.map(entry=>({entry,score:score(entry)})).filter(item=>item.score>=0).sort((a,b)=>b.score-a.score).map(item=>item.entry);
}

export const glossary = [
  ["CPU Load","Доля времени, когда процессор или его ядро заняты работой."],
  ["Private Memory","Память, выделенная только этому процессу. Может включать страницы вне физической ОЗУ."],
  ["Working Set","Страницы процесса, которые сейчас находятся в физической памяти. Может включать общие страницы."],
  ["Process I/O","Объём ввода и вывода, учтённый Windows для процесса. Может включать операции помимо дисковых."],
  ["NVMe Composite Temperature","Сводная температура, рассчитанная самим накопителем и указанная в его журнале состояния NVMe."],
  ["SMART","Телеметрия состояния накопителя. Набор атрибутов и их единицы зависят от устройства."],
  ["PCIe","Шина устройств. Текущее поколение связи и число линий могут отличаться от максимальных."],
  ["XMP","Профиль частоты и таймингов памяти. Чтение профиля само по себе не подтверждает его применение."],
  ["Resizable BAR","Возможность ОС адресовать больший диапазон видеопамяти через PCIe."],
  ["DNS latency","Время между запросом DNS и получением ответа. Кэш может влиять на результат."],
  ["P95","Уровень, в который укладывается примерно 95% измерений в выборке."],
  ["Packet Loss","Доля запросов, для которых ответ не получен вовремя."],
  ["Scan Coverage","Часть выбранной области, которую охватило сканирование с учётом отказов и пропусков."],
  ["Logical Size","Длина содержимого файла в байтах."],
  ["Allocated Size","Место, выделенное файловой системой для содержимого файла."],
  ["Hard Links","Несколько имён одного файла. Удаление одного имени освобождает место только при удалении последней ссылки."],
  ["Digital Signature","Подпись подтверждает целостность и позволяет проверить издателя при доверенной цепочке."],
  ["Diagnostic Confidence","Уверенность вывода с учётом доступности и качества исходных данных."],
] as const;
