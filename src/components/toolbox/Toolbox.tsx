import { lazy, Suspense, useState, type ComponentType } from "react";
import { ArrowLeft, Braces, Binary, Code2, Fingerprint, Hash, KeyRound, Link2, QrCode, Search, Star, Timer, Type, Workflow } from "lucide-react";
import { useToolDestination } from "../../hooks/useToolDestination";
import { Feedback } from "../ui/Feedback";
import { ModuleHeader } from "../ui/ModuleHeader";
import "./Toolbox.css";

const pick = (exported:"Passwords"|"Qr"|"UrlCleaner"|"Identifiers"|"Timestamp") => lazy(()=>import("./Generators").then(module=>({default:module[exported]})));
const editor = (exported:"JsonTools"|"JsonCompare"|"TextCompare"|"TextTools") => lazy(()=>import("./Editors").then(module=>({default:module[exported]})));
const convert = (exported:"Base64Tool"|"HexTool"|"HashTool") => lazy(()=>import("./Converters").then(module=>({default:module[exported]})));
const tools = [
  {id:"password",name:"Генератор паролей",tags:"Password Generator CSPRNG",category:"Безопасность и приватность",description:"Пароли с заданными группами и исключениями.",icon:KeyRound,Page:pick("Passwords")},
  {id:"url",name:"Очистка URL",tags:"URL Cleaner UTM",category:"Безопасность и приватность",description:"Удаление известных параметров отслеживания.",icon:Link2,Page:pick("UrlCleaner")},
  {id:"hash",name:"Генератор хешей",tags:"Hash SHA-256 SHA-512 SHA-1 MD5",category:"Безопасность и приватность",description:"Контрольные суммы текста и локальных файлов.",icon:Hash,Page:convert("HashTool")},
  {id:"json",name:"Редактор JSON",tags:"JSON Tools format",category:"Разработка",description:"Форматирование, проверка, поиск и дерево.",icon:Braces,Page:editor("JsonTools")},
  {id:"json_compare",name:"Сравнение JSON",tags:"JSON Compare diff",category:"Разработка",description:"Отличия объектов и массивов по путям.",icon:Workflow,Page:editor("JsonCompare")},
  {id:"text_compare",name:"Сравнение текста",tags:"Text Compare diff",category:"Текст",description:"Построчное сравнение с учётом выбранных параметров.",icon:Code2,Page:editor("TextCompare")},
  {id:"text",name:"Текстовые операции",tags:"Text Tools Unicode",category:"Текст",description:"Подсчёт, очистка и преобразование строк.",icon:Type,Page:editor("TextTools")},
  {id:"base64",name:"Конвертер Base64",tags:"Base64URL encode decode",category:"Конвертеры",description:"Кодирование текста и байтов в Base64 и обратно.",icon:Binary,Page:convert("Base64Tool")},
  {id:"hex",name:"Конвертер HEX",tags:"Hexadecimal Binary Decimal",category:"Конвертеры",description:"Байты, UTF‑8 и целые числа в разных системах.",icon:Binary,Page:convert("HexTool")},
  {id:"timestamp",name:"Конвертер времени",tags:"Timestamp UTC ISO Unix",category:"Конвертеры",description:"Unix Timestamp, ISO 8601 и часовые пояса.",icon:Timer,Page:pick("Timestamp")},
  {id:"qr",name:"Генератор QR-кодов",tags:"QR Code Generator Wi-Fi",category:"Генераторы",description:"Текст, URL, Wi‑Fi, письмо или контакт.",icon:QrCode,Page:pick("Qr")},
  {id:"uuid",name:"Генератор UUID",tags:"UUID v4 v7 GUID",category:"Генераторы",description:"Генерация и проверка идентификаторов.",icon:Fingerprint,Page:pick("Identifiers")},
] satisfies {id:string;name:string;tags:string;category:string;description:string;icon:typeof KeyRound;Page:ComponentType}[];

const preference="aurora.toolbox.favorites.v1";
function favorites() {
  try {
    const value:unknown=JSON.parse(localStorage.getItem(preference)??"[]");
    return Array.isArray(value)?value.filter((id):id is string=>typeof id==="string"&&tools.some(tool=>tool.id===id)):[];
  } catch {return [];}
}

export function Toolbox() {
  const [active,setActive]=useState("");
  useToolDestination("toolbox",setActive);
  const [query,setQuery]=useState("");
  const [starred,setStarred]=useState(favorites);
  const [only,setOnly]=useState(false);
  const tool=tools.find(item=>item.id===active);
  const needle=query.trim().toLocaleLowerCase("ru");
  const found=tools.filter(item=>(!only||starred.includes(item.id))&&[item.name,item.description,item.tags,item.category].some(text=>text.toLocaleLowerCase("ru").includes(needle)));
  function toggle(id:string) {
    const next=starred.includes(id)?starred.filter(key=>key!==id):[...starred,id];
    setStarred(next);
    try {localStorage.setItem(preference,JSON.stringify(next));} catch { /* Favorites remain usable in this session. */ }
  }
  return <div className="avs-module toolbox" data-tool-id={tool?"toolbox."+tool.id:undefined}>
    <ModuleHeader module="toolbox" title={tool?.name??"Инструменты"} description={tool?.description??"Локальные инструменты для текста, данных и повседневных задач"}
      actions={tool&&<button className="nexus-button" type="button" onClick={()=>setActive("")}><ArrowLeft size={16}/> Все инструменты</button>}/>
    {tool?<><div className="tool-controls">
      <label className="tool-inline">Перейти <select value={active} onChange={e=>setActive(e.target.value)}>{tools.map(item=><option value={item.id} key={item.id}>{item.name}</option>)}</select></label>
      <button type="button" className="nexus-button" aria-pressed={starred.includes(active)} onClick={()=>toggle(active)}><Star size={15}/> Избранное</button>
    </div><Suspense fallback={<Feedback kind="skeleton" title="Загрузка инструмента…"/>}><section className="tool-panel" key={active}><tool.Page/></section></Suspense></>:
    <>
      <div className="tool-controls"><label className="tool-search"><Search size={16}/><input aria-label="Поиск инструментов" placeholder="Поиск инструментов" value={query} maxLength={120} onChange={e=>setQuery(e.target.value)}/></label>
        <button type="button" className="nexus-button" aria-pressed={only} onClick={()=>setOnly(!only)}><Star size={15}/> Избранное</button></div>
      {found.length===0&&<p className="tool-feedback">{only&&!query?"Добавьте инструмент в избранное кнопкой со звездой.":"Инструменты по этому запросу не найдены."}</p>}
      {[...new Set(found.map(item=>item.category))].map(category=><section className="tool-group" key={category}>
        <h3>{category}</h3><div className="tool-grid">{found.filter(item=>item.category===category).map(item=>
          <article className="tool-card" key={item.id}>
            <button type="button" className="tool-card-open" onClick={()=>setActive(item.id)}>
              <span className="tool-icon"><item.icon size={20}/></span><strong>{item.name}</strong><span>{item.description}</span>
            </button>
            <button type="button" className="tool-star" aria-label={"Избранное · "+item.name} aria-pressed={starred.includes(item.id)} onClick={()=>toggle(item.id)}><Star size={16}/></button>
          </article>)}</div>
      </section>)}
    </>}
  </div>;
}
