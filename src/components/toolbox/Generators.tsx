import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { copyTextToClipboard } from "../../lib/studio";
import { cleanUrl, passwords, qrPayload, uuid, validateUuid, type CharacterGroup, type QrType } from "../../lib/toolbox/privacy";
import { convertTime, type TimeSource } from "../../lib/toolbox/time";
import { Controls, Editor, Feedback, OutputButtons, saveOutput, Toggle, useActions } from "./shared";

const classes: [CharacterGroup,string][]=[["upper","A–Z"],["lower","a–z"],["numbers","0–9"],["special","Специальные символы"]];
export function Passwords() {
  const action=useActions();
  const [length,setLength]=useState(20), [count,setCount]=useState(1);
  const [groups,setGroups]=useState<CharacterGroup[]>(classes.map(([id])=>id));
  const [similar,setSimilar]=useState(true), [excluded,setExcluded]=useState(""),[show,setShow]=useState(false);
  const [output,setOutput]=useState<ReturnType<typeof passwords>>();
  return <>
    <Controls>
      <label className="tool-inline tool-number">Длина<input type="number" min="4" max="128" value={length} onChange={e=>setLength(Number(e.target.value))}/></label>
      <label className="tool-inline tool-number">Количество<input type="number" min="1" max="32" value={count} onChange={e=>setCount(Number(e.target.value))}/></label>
      {classes.map(([id,label])=><Toggle key={id} checked={groups.includes(id)} change={on=>setGroups(list=>on?[...list,id]:list.filter(item=>item!==id))}>{label}</Toggle>)}
    </Controls>
    <Toggle checked={similar} change={setSimilar}>Исключить похожие символы</Toggle>
    <label className="tool-field">Исключить символы<input value={excluded} maxLength={256} onChange={e=>setExcluded(e.target.value)} autoComplete="off" spellCheck={false}/></label>
    <Controls>
      <button type="button" className="nexus-button" onClick={()=>void action.run(()=>{setShow(false);setOutput(undefined);setOutput(passwords({length,count,groups,similar,excluded}));})}>Сгенерировать пароли</button>
      {output&&<><button type="button" className="nexus-button" onClick={()=>setShow(!show)}>{show?"Скрыть":"Показать"}</button>
      <button type="button" className="nexus-button" onClick={()=>{setOutput(undefined);setShow(false);}}>Очистить</button></>}
    </Controls>
    {output&&<>
      <ul className="tool-list">{output.values.map((value,i)=><li key={i}><Controls>
        <input aria-label={"Пароль "+(i+1)} type={show?"text":"password"} value={value} readOnly autoComplete="off" spellCheck={false}/>
        <button type="button" className="nexus-button" onClick={()=>void action.run(async()=>{await copyTextToClipboard(value);action.setNotice("Пароль скопирован.");})}>Копировать {i+1}</button>
      </Controls></li>)}</ul>
      <small>Около {output.entropy.toFixed(1)} бит энтропии на пароль. Пространство вариантов <span title={output.combinations}>{output.combinations.length>24?output.combinations.slice(0,1)+","+output.combinations.slice(1,5)+" × 10^"+(output.combinations.length-1):output.combinations}</span>. Оценка относится к параметрам этого генератора. Копирование передаёт пароль в системный буфер.</small>
    </>}
    <Feedback {...action}/>
  </>;
}

export function UrlCleaner() {
  const [input,setInput]=useState(""),[entries,setEntries]=useState<number[]|undefined>(),[source,setSource]=useState("");
  const action=useActions();
  const output=source?cleanUrl(source,entries):null;
  return <>
    <Editor label="Исходный URL" value={input} change={value=>{setInput(value);setSource("");}} rows={3} limit={16384}/>
    <Controls><button type="button" className="nexus-button" onClick={()=>void action.run(()=>{cleanUrl(input);setEntries(undefined);setSource(input);})}>Проверить параметры</button>
    <button type="button" className="nexus-button" onClick={()=>{setInput("");setSource("");action.setError("");}}>Очистить</button></Controls>
    {output&&<>
      {output.locked&&<p className="tool-feedback">Обнаружены признаки подписи или авторизации. Изменение ссылки может нарушить доступ, поэтому параметры сохранены.</p>}
      <Editor label="Очищенный URL" value={output.url} readOnly rows={3}/>
      <button type="button" className="nexus-button" onClick={()=>void action.run(async()=>{await copyTextToClipboard(output.url);action.setNotice("Ссылка скопирована.");})}>Копировать URL</button>
      {!output.items.length&&<small>В строке запроса нет параметров.</small>}
      <ul className="tool-list">{output.items.map(item=><li key={item.index}><label className="tool-toggle">
        <input type="checkbox" checked={item.removed} disabled={!item.allowed} onChange={e=>{
          const removed=output.items.filter(x=>x.removed).map(x=>x.index);
          setEntries(e.target.checked?[...removed,item.index]:removed.filter(id=>id!==item.index));
        }}/><strong>{item.key||"Пустой ключ"}</strong><small>{item.removed?"Удалён":"Сохранён"} · {item.reason}</small>
      </label></li>)}</ul>
    </>}
    <Feedback {...action}/>
  </>;
}

type Matrix={width:number;dark:boolean[]};
const types:Record<QrType,string>={text:"Текст",url:"URL",wifi:"Wi‑Fi",email:"Письмо",contact:"Контакт"};
const nameOf:Record<string,string>={text:"Текст",ssid:"Имя сети",password:"Пароль сети",email:"Email",subject:"Тема письма",name:"Имя",phone:"Телефон"};
function qrImage(matrix:Matrix,size:number,margin:number,fore:string,back:string) {
  const cells=matrix.width+2*margin, scale=Math.floor(size/cells), origin=Math.floor((size-cells*scale)/2)+margin*scale;
  if(scale<1) throw new Error("Увеличьте размер изображения для этого QR-кода.");
  const luminance=(hex:string)=>{
    const channels=[1,3,5].map(i=>parseInt(hex.slice(i,i+2),16)/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4);
    return channels[0]*.2126+channels[1]*.7152+channels[2]*.0722;
  };
  const canvas=document.createElement("canvas");canvas.width=canvas.height=size;
  const ctx=canvas.getContext("2d");if(!ctx)throw new Error("Графический контекст недоступен.");
  ctx.fillStyle=back;ctx.fillRect(0,0,size,size);ctx.fillStyle=fore;
  const runs:string[]=[];
  matrix.dark.forEach((dark,i)=>{if(!dark)return;const x=origin+(i%matrix.width)*scale,y=origin+Math.floor(i/matrix.width)*scale;
    ctx.fillRect(x,y,scale,scale);runs.push("M"+x+" "+y+"h"+scale+"v"+scale+"h-"+scale+"z");});
  const svg='<svg xmlns="http://www.w3.org/2000/svg" width="'+size+'" height="'+size+'" viewBox="0 0 '+size+' '+size+'" shape-rendering="crispEdges"><rect width="'+size+'" height="'+size+'" fill="'+back+'"/><path fill="'+fore+'" d="'+runs.join("")+'"/></svg>';
  return {canvas,svg,warning:scale<3||margin<4||luminance(back)-luminance(fore)<.45?"Для надёжного чтения используйте тёмный узор, светлый фон, поле от четырёх модулей и более крупное изображение.":""};
}
export function Qr() {
  const action=useActions();
  const [type,setType]=useState<QrType>("text"),[fields,setFields]=useState<Record<string,string>>({});
  const [size,setSize]=useState(512),[margin,setMargin]=useState(4),[level,setLevel]=useState("M");
  const [fore,setFore]=useState("#111827"),[back,setBack]=useState("#ffffff");
  const [image,setImage]=useState<{png:Blob;svg:string;warning:string;preview:string}>();
  const keys=type==="wifi"?["ssid","password"]:type==="email"?["email","subject","text"]:type==="contact"?["name","phone","email"]:["text"];
  function update(key:string,value:string){setFields(data=>({...data,[key]:value}));setImage(undefined);}
  return <>
    <label className="tool-inline">Тип QR<select value={type} onChange={e=>{setType(e.target.value as QrType);setFields({});setImage(undefined);}}>{Object.entries(types).map(([key,label])=><option value={key} key={key}>{label}</option>)}</select></label>
    {keys.map(key=> key==="text"?<Editor key={key} label={type==="url"?"HTTP(S) URL":type==="email"?"Текст письма":"Текст"} value={fields[key]??""} change={value=>update(key,value)} rows={3} limit={2953}/>:
      <label key={key} className="tool-field">{nameOf[key]}<input type={key==="password"?"password":"text"} value={fields[key]??""} maxLength={512} onChange={e=>update(key,e.target.value)} autoComplete="off" spellCheck={false}/></label>)}
    {type==="wifi"&&<Controls>
      <label className="tool-inline">Тип защиты<select value={fields.auth??"WPA"} onChange={e=>update("auth",e.target.value)}><option value="WPA">WPA / WPA2</option><option>WEP</option><option value="nopass">Открытая сеть</option></select></label>
      <Toggle checked={fields.hidden==="true"} change={value=>update("hidden",String(value))}>Скрытая сеть</Toggle>
    </Controls>}
    <Controls>
      <label className="tool-inline tool-number">Размер, px<input type="number" min="128" max="2048" value={size} onChange={e=>{setSize(Number(e.target.value));setImage(undefined);}}/></label>
      <label className="tool-inline tool-number">Поле, модулей<input type="number" min="0" max="16" value={margin} onChange={e=>{setMargin(Number(e.target.value));setImage(undefined);}}/></label>
      <label className="tool-inline">Коррекция<select value={level} onChange={e=>{setLevel(e.target.value);setImage(undefined);}}>{["L","M","Q","H"].map(x=><option key={x}>{x}</option>)}</select></label>
      <label className="tool-inline">Код<input type="color" value={fore} onChange={e=>{setFore(e.target.value);setImage(undefined);}}/></label>
      <label className="tool-inline">Фон<input type="color" value={back} onChange={e=>{setBack(e.target.value);setImage(undefined);}}/></label>
    </Controls>
    <Controls>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>void action.run(async()=>{
        if(!Number.isInteger(size)||size<128||size>2048||!Number.isInteger(margin)||margin<0||margin>16) throw new Error("Введите размер 128–2048 пикселей и поле 0–16 модулей.");
        const matrix=await invoke<Matrix>("toolbox_qr",{text:qrPayload(type,fields),correction:level});
        const {canvas,svg,warning}=qrImage(matrix,size,margin,fore,back);
        const png=await new Promise<Blob>((resolve,reject)=>canvas.toBlob(blob=>blob?resolve(blob):reject(new Error("Не удалось сформировать PNG.")),"image/png"));
        const preview=await new Promise<string>((resolve,reject)=>{
          const reader=new FileReader();
          reader.onload=()=>resolve(String(reader.result));
          reader.onerror=()=>reject(new Error("Не удалось прочитать предпросмотр PNG."));
          reader.readAsDataURL(png);
        });
        setImage({png,svg,warning,preview});
      })}>Создать QR-код</button>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>{setFields({});setImage(undefined);action.setError("");}}>Очистить</button>
    </Controls>
    {image&&<>
      <img className="tool-qr" alt="Предпросмотр QR-кода" width={size} height={size} src={image.preview}/>
      {image.warning&&<small>{image.warning}</small>}
      <Controls>
        <button className="nexus-button" type="button" disabled={action.pending} onClick={()=>void action.run(async()=>{if(await saveOutput("png",new Uint8Array(await image.png.arrayBuffer())))action.setNotice("PNG сохранён.");})}>Экспорт PNG</button>
        <button className="nexus-button" type="button" disabled={action.pending} onClick={()=>void action.run(async()=>{if(await saveOutput("svg",image.svg))action.setNotice("SVG сохранён.");})}>Экспорт SVG</button>
        {typeof ClipboardItem!=="undefined"&&navigator.clipboard?.write&&<button className="nexus-button" type="button" disabled={action.pending} onClick={()=>void action.run(async()=>{
          await navigator.clipboard.write([new ClipboardItem({"image/png":image.png})]);action.setNotice("Изображение скопировано.");
        })}>Копировать изображение</button>}
      </Controls>
    </>}
    <Feedback {...action}/>
  </>;
}

export function Identifiers() {
  const action=useActions();
  const [version,setVersion]=useState<4|7>(4),[count,setCount]=useState(1),[upper,setUpper]=useState(false),[dash,setDash]=useState(true);
  const [output,setOutput]=useState<string>(),[input,setInput]=useState(""),[validation,setValidation]=useState("");
  return <><Controls>
    <label className="tool-inline">Версия<select value={version} onChange={e=>setVersion(e.target.value==="4"?4:7)}><option value={4}>UUID v4</option><option value={7}>UUID v7</option></select></label>
    <label className="tool-inline tool-number">Количество<input type="number" min="1" max="100" value={count} onChange={e=>setCount(Number(e.target.value))}/></label>
    <Toggle checked={upper} change={setUpper}>Прописные HEX-цифры</Toggle><Toggle checked={dash} change={setDash}>С дефисами</Toggle>
  </Controls>
  <button type="button" className="nexus-button" onClick={()=>void action.run(()=>{if(!Number.isInteger(count)||count<1||count>100)throw new Error("Укажите количество от 1 до 100.");setOutput(Array.from({length:count},()=>uuid(version,upper,dash)).join("\n"));})}>Сгенерировать UUID</button>
  <Editor label="Результат UUID" readOnly value={output??""} rows={4}/><OutputButtons value={output} clear={()=>{setInput("");setOutput(undefined);setValidation("");}}/>
  <label className="tool-field">UUID для проверки<input value={input} maxLength={80} onChange={e=>{setInput(e.target.value);setValidation("");}}/></label>
  <button type="button" className="nexus-button" onClick={()=>{const match=validateUuid(input);setValidation(match?"Формат корректен · "+match.variant+(match.version===null?"":" · версия "+match.version):"Некорректный формат UUID.");}}>Проверить UUID</button>
  <Feedback {...action} notice={validation||action.notice}/>
  </>;
}

const times:Record<TimeSource,string>={seconds:"Unix · секунды",milliseconds:"Unix · миллисекунды",iso:"ISO 8601 со смещением",wall:"Дата и время в выбранном поясе"};
export function Timestamp() {
  const action=useActions();
  const [mode,setMode]=useState<TimeSource>("seconds"),[input,setInput]=useState(""),[zone,setZone]=useState("UTC");
  const [output,setOutput]=useState(""),[warning,setWarning]=useState("");
  const local=useRef(Intl.DateTimeFormat().resolvedOptions().timeZone);
  const execute=(value:string,source:TimeSource)=>{setOutput("");setWarning("");const data=convertTime(value,source,zone,local.current);
    setWarning(data.warning);setOutput(data.values.map(row=>["Unix, секунды: "+row.seconds,"Unix, миллисекунды: "+row.ms,
      "ISO / UTC: "+row.iso,"Локальное время: "+row.local,"Выбранный пояс: "+row.zone].join("\n")).join("\n\n"));};
  return <>
    <Controls><label className="tool-inline">Формат ввода<select value={mode} onChange={e=>setMode(e.target.value as TimeSource)}>{Object.entries(times).map(([key,label])=><option key={key} value={key}>{label}</option>)}</select></label>
      <label className="tool-inline">Часовой пояс IANA<input list="toolbox-zones" value={zone} maxLength={100} onChange={e=>setZone(e.target.value)}/></label>
      <datalist id="toolbox-zones">{[...new Set([local.current,"UTC","Europe/Moscow","Europe/Berlin","America/New_York","Asia/Qyzylorda","Asia/Tokyo","Australia/Lord_Howe"])].map(s=><option key={s} value={s}/>)}</datalist>
    </Controls>
    <label className="tool-field">Дата или метка<input value={input} maxLength={80} onChange={e=>setInput(e.target.value)} placeholder={mode==="iso"?"2026-12-03T18:30:00+05:00":mode==="wall"?"2026-12-03T18:30:00":"0"}/></label>
    <Controls><button className="nexus-button" type="button" onClick={()=>void action.run(()=>execute(input,mode))}>Преобразовать время</button>
      <button className="nexus-button" type="button" onClick={()=>void action.run(()=>{const value=String(Date.now());setMode("milliseconds");setInput(value);execute(value,"milliseconds");})}>Текущее время</button></Controls>
    {warning&&<p className="tool-feedback" role="status">{warning}</p>}
    <Editor label="Преобразованное время" readOnly value={output} rows={6}/><OutputButtons value={output||undefined} clear={()=>{setInput("");setOutput("");setWarning("");}}/>
    <Feedback {...action}/>
  </>;
}
