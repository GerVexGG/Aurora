import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { copyTextToClipboard } from "../../lib/studio";
import { compareJson, JSON_MAX, writeJson, type Change, type Hit, type Node } from "../../lib/toolbox/json";
import { Controls, Editor, Feedback, Import, OutputButtons, fileText, Toggle, useActions, useWorker } from "./shared";

function Tree({node,label:fullLabel}:{node:Node;label:string}) {
  const label=fullLabel.length>260?fullLabel.slice(0,260)+"…":fullLabel;
  const [open,setOpen]=useState(false),[visible,setVisible]=useState(40);
  const action=useActions();
  const copy=<button type="button" className="tool-tree-copy" onClick={()=>void action.run(async()=>{
    const value=writeJson(node);await copyTextToClipboard(value);action.setNotice("Значение скопировано.");
  })}>Копировать</button>;
  if(node.kind!=="object"&&node.kind!=="array") return <div className="tool-tree-node"><strong>{label} · </strong><code>{node.raw.length>240?node.raw.slice(0,240)+"…":node.raw}</code>{copy}<Feedback {...action}/></div>;
  return <details open={open} onToggle={event=>setOpen(event.currentTarget.open)}>
    <summary>{label} · {node.kind==="object"?"Объект":"Массив"} · {node.children.length}</summary>
    {open&&<>{copy}<Feedback {...action}/>
      {node.kind==="object"?node.children.slice(0,visible).map((child,index)=><Tree key={index} node={child.value} label={child.key}/>)
        :node.children.slice(0,visible).map((child,index)=><Tree key={index} node={child} label={String(index)}/>)}
      {visible<node.children.length&&<button type="button" className="nexus-button" onClick={()=>setVisible(visible+40)}>Ещё 40</button>}
    </>}
  </details>;
}
type JsonResult={root:Node;text:string;repeats:number;warnings:string[]};
export function JsonTools() {
  const action=useActions(),work=useWorker();
  const [source,setSource]=useState(""),[indent,setIndent]=useState<number|string>(2),[query,setQuery]=useState("");
  const [result,setResult]=useState<JsonResult>(),[hits,setHits]=useState<Hit[]|null>(null);
  function input(value:string){setSource(value);setResult(undefined);setHits(null);}
  async function execute(mode:"format"|"compact"|"validate") {
    setResult(undefined);setHits(null);
    const parsed=await work<JsonResult>({tool:"json",input:source,indent:mode==="format"?indent:0});
    setResult(mode==="validate"?{...parsed,text:source}:parsed);
    action.setNotice(parsed.repeats?"Синтаксис корректен. Есть повторяющиеся ключи.":"Синтаксис корректен.");
  }
  return <>
    <div className="tool-split"><Editor label="Исходный JSON" value={source} change={input} limit={JSON_MAX}/>
      <Editor label="Результат JSON" value={result?.text??""} readOnly/></div>
    <Controls>
      <Import accept=".json,application/json,text/plain" limit={JSON_MAX} loaded={data=>input(fileText(data))}/>
      <label className="tool-inline">Отступ<select value={indent} onChange={e=>setIndent(e.target.value==="\t"?"\t":Number(e.target.value))}>
        <option value={2}>2 пробела</option><option value={4}>4 пробела</option><option value={8}>8 пробелов</option><option value={"\t"}>Табуляция</option>
      </select></label>
      {([["format","Форматировать"],["compact","Минифицировать"],["validate","Проверить"]] as const).map(([mode,label])=>
        <button key={mode} type="button" className="nexus-button" disabled={action.pending} onClick={()=>void action.run(()=>execute(mode))}>{label}</button>)}
    </Controls>
    <OutputButtons value={result?.text} kind="json" clear={()=>input("")} swap={result&&result.text.length<=JSON_MAX?()=>input(result.text):undefined}/>
    <Feedback {...action}/>
    {result&&<>
      {result.repeats>0&&<details className="tool-feedback"><summary>Повторяющихся ключей {result.repeats}. Все исходные записи сохранены.</summary>
        <ul>{result.warnings.map((warning,index)=><li key={index}>{warning}</li>)}</ul>
      </details>}
      <Controls>
        <input aria-label="Поиск по JSON" placeholder="Ключ или значение" maxLength={150} value={query} onChange={e=>setQuery(e.target.value)}/>
        <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>void action.run(async()=>setHits(
          await work<Hit[]>({tool:"json_search",input:source,query})
        ))}>Найти</button>
      </Controls>
      {hits&&<section className="tool-tree" aria-label="Результаты поиска">
        {hits.length===0?<p>Совпадений нет.</p>:hits.map((hit,index)=><Tree key={index} node={hit.value} label={hit.path||"/"}/>)}
      </section>}
      <section className="tool-tree" aria-label="Дерево JSON"><Tree node={result.root} label="Корень"/></section>
    </>}
  </>;
}
const labels:Record<Change["kind"],string>={add:"Добавлено",remove:"Удалено",value:"Значение",type:"Тип",order:"Порядок"};
function CompareInput({left,right,setLeft,setRight,json}:{left:string;right:string;setLeft:(s:string)=>void;setRight:(s:string)=>void;json?:boolean}) {
  const limit=json?JSON_MAX:2*1024*1024;
  return <div className="tool-split">
    <div><Editor label="Источник A" value={left} change={setLeft} limit={limit}/><Import label="Загрузить файл A" limit={limit} loaded={data=>setLeft(fileText(data))}/></div>
    <div><Editor label="Источник B" value={right} change={setRight} limit={limit}/><Import label="Загрузить файл B" limit={limit} loaded={data=>setRight(fileText(data))}/></div>
  </div>;
}
function Jump({length,index,setIndex}:{length:number;index:number;setIndex:(next:number)=>void}) {
  if(!length)return null;
  return <Controls>
    <button type="button" className="nexus-button" disabled={index<=0} onClick={()=>setIndex(index-1)}>Предыдущее отличие</button>
    <span>{Math.max(0,index)+1} из {length}</span>
    <button type="button" className="nexus-button" disabled={index>=length-1} onClick={()=>setIndex(index+1)}>Следующее отличие</button>
  </Controls>;
}

interface DiffBranch { label:string; path:string; children:Map<string,DiffBranch>; entries:number[] }
function treeOfChanges(changes:Change[]) {
  const root:DiffBranch={label:"Корень",path:"",children:new Map(),entries:[]};
  changes.forEach((change,index)=>{
    let node=root;
    for(const segment of change.path ? change.path.slice(1).split("/") : []) {
      let child=node.children.get(segment);
      if(!child) {
        child={label:segment.replace(/~1/g,"/").replace(/~0/g,"~")||'""',path:node.path+"/"+segment,children:new Map(),entries:[]};
        node.children.set(segment,child);
      }
      node=child;
    }
    node.entries.push(index);
  });
  return root;
}

function DiffTree({branch,selected,changes,target}:{branch:DiffBranch;selected:number;changes:Change[];target:(node:HTMLDivElement|null)=>void}) {
  const path=changes[selected]?.path;
  const reveal=branch.path===""||path===branch.path||path?.startsWith(branch.path+"/");
  return <details open={reveal||undefined}>
    <summary>{branch.label}</summary>
    {branch.entries.map(index=>{
      const change=changes[index];
      return <div className="tool-compare-row" key={index} data-selected={index===selected} ref={index===selected?target:undefined}>
        <strong>{labels[change.kind]}</strong><p>A · {change.before??"—"}</p><p>B · {change.after??"—"}</p>
      </div>;
    })}
    {[...branch.children.values()].map(child=><DiffTree key={child.path} branch={child} selected={selected} changes={changes} target={target}/>)}
  </details>;
}

export function JsonCompare() {
  const action=useActions(),work=useWorker();
  const [left,setLeft]=useState(""),[right,setRight]=useState(""),[order,setOrder]=useState(true);
  const [filter,setFilter]=useState<Change["kind"]|"">(""),[split,setSplit]=useState(true),[current,setCurrent]=useState(0);
  const [result,setResult]=useState<ReturnType<typeof compareJson>>();
  const list=result?.changes.filter(item=>!filter||item.kind===filter)??[];
  const target=useRef<HTMLDivElement>(null);
  function jump(next:number){setCurrent(next);window.requestAnimationFrame(()=>target.current?.scrollIntoView({block:"nearest"}));}
  return <>
    <CompareInput left={left} right={right} setLeft={value=>{setLeft(value);setResult(undefined);}} setRight={value=>{setRight(value);setResult(undefined);}} json/>
    <Toggle checked={order} change={setOrder}>Игнорировать порядок ключей объектов</Toggle>
    <Controls>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>void action.run(async()=>{
        setResult(undefined);setCurrent(0);setResult(await work({tool:"json_compare",left,right,ignoreOrder:order}));
      })}>Сравнить JSON</button>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>{setLeft(right);setRight(left);setResult(undefined);}}>Поменять A и B</button>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>{setLeft("");setRight("");setResult(undefined);}}>Очистить</button>
    </Controls>
    <Feedback {...action}/>
    {result&&(result.ambiguous?<p className="tool-feedback" role="status">Сравнение неоднозначно: в документах повторяется {result.repeats} ключей. Проверьте их в редакторе JSON.</p>:<>
      <p className="tool-feedback">Всего отличий {result.total}{result.truncated?" · часть строк скрыта по лимиту":""}</p>
      <Controls><label className="tool-inline">Изменения<select value={filter} onChange={e=>{setFilter(e.target.value as Change["kind"]|"");setCurrent(0);}}>
        <option value="">Все</option>{Object.entries(labels).map(([key,label])=><option value={key} key={key}>{label}</option>)}
      </select></label><Toggle checked={split} change={setSplit}>Две колонки</Toggle></Controls>
      <Jump length={list.length} index={current} setIndex={jump}/>
      {list.length===0?<p className="tool-feedback">В выбранной категории отличий нет.</p>:
        <div className={"tool-diff"+(split?"":" tool-tree")} aria-label="Отличия JSON">
          {split?list.map((item,index)=><div className="tool-compare-row" key={index} data-selected={index===current} ref={index===current?target:undefined}>
            <strong>{labels[item.kind]} · {item.path||"Корень"}</strong>
            <div className="tool-split"><pre className="tool-diff-pair">{item.before??"—"}</pre><pre className="tool-diff-pair">{item.after??"—"}</pre></div>
          </div>):<DiffTree branch={treeOfChanges(list)} selected={current} changes={list} target={node=>{target.current=node;}}/>}
        </div>}
      <OutputButtons kind="json" value={JSON.stringify(result,null,2)}/>
    </>)}
  </>;
}

type Line={tag:"insert"|"delete"|"equal"|"gap";old:number|null;new:number|null;value:string};
interface TextDiff {exact:boolean;equivalent:boolean|null;diff:{lines:Line[];added:number;removed:number;truncated:boolean;approximate:boolean}}
export function TextCompare() {
  const action=useActions();
  const [left,setLeft]=useState(""),[right,setRight]=useState(""),[spaces,setSpaces]=useState(false),[letter,setLetter]=useState(false),
    [endings,setEndings]=useState(true),[split,setSplit]=useState(true),[index,setIndex]=useState(0),[result,setResult]=useState<TextDiff>();
  const pane=useRef<HTMLDivElement>(null);
  const lines=result?.diff.lines??[];
  const changes=lines.flatMap((line,row)=>line.tag==="insert"||line.tag==="delete"?[row]:[]);
  function jump(next:number){setIndex(next);pane.current?.querySelector('[data-row="'+changes[next]+'"]')?.scrollIntoView({block:"nearest"});}
  function show(line:Line,number:number|null,tag:string,mark=false) {
    return <div className="tool-diff-line" data-tag={tag}><small>{number??""}</small><span>{mark?(tag==="insert"?"+ ":tag==="delete"?"− ":"  "):""}{tag==="gap"?"⋯":number===null?"":line.value.replace(/\r?\n$/,"")}</span></div>;
  }
  return <>
    <CompareInput left={left} right={right} setLeft={value=>{setLeft(value);setResult(undefined);}} setRight={value=>{setRight(value);setResult(undefined);}}/>
    <Controls>
      <Toggle checked={spaces} change={setSpaces}>Игнорировать пробелы</Toggle><Toggle checked={letter} change={setLetter}>Игнорировать регистр</Toggle>
      <Toggle checked={endings} change={setEndings}>Приравнять CRLF и LF</Toggle>
    </Controls>
    <Controls><button type="button" className="nexus-button" disabled={action.pending} onClick={()=>void action.run(async()=>{
      setResult(undefined);setIndex(0);setResult(await invoke<TextDiff>("toolbox_text_diff",{left,right,options:{spaces,case:letter,line_endings:endings}}));
    })}>Сравнить текст</button>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>{setLeft(right);setRight(left);setResult(undefined);}}>Поменять A и B</button>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>{setLeft("");setRight("");setResult(undefined);}}>Очистить</button>
    </Controls>
    <Feedback {...action}/>
    {result&&<>
      <p className="tool-feedback">{result.exact?"Исходные тексты совпадают.":result.equivalent?"Различия исчезают с выбранными параметрами.":result.equivalent===null?"Точное совпадение с параметрами не подтверждено.":"Добавлено строк "+result.diff.added+", удалено "+result.diff.removed+"."}
      {result.diff.truncated&&" Предпросмотр ограничен."}{result.diff.approximate&&" Достигнут бюджет алгоритма сравнения."}</p>
      <Toggle checked={split} change={setSplit}>Две колонки</Toggle>
      <Jump length={changes.length} index={index} setIndex={jump}/>
      <div className="tool-diff" ref={pane} tabIndex={0} aria-label="Отличия текста">
        {lines.map((line,i)=><div key={i} data-row={i} className="tool-compare-row" data-selected={changes[index]===i}>
          {split?<div className="tool-split">{show(line,line.old,line.tag==="insert"?"empty":line.tag)}{show(line,line.new,line.tag==="delete"?"empty":line.tag)}</div>:
            show(line,line.new??line.old,line.tag,true)}
        </div>)}
      </div>
    </>}
  </>;
}
const textOptions=[["stats","Статистика"],["upper","Верхний регистр"],["lower","Нижний регистр"],["spaces","Убрать лишние пробелы"],
  ["empty","Удалить пустые строки"],["unique","Удалить повторы"],["sort","Сортировать строки"],["lf","Окончания LF"],["crlf","Окончания CRLF"]];
type Stats={chars:number;words:number;lines:number;bytes:number};
export function TextTools() {
  const action=useActions(),work=useWorker();
  const [input,setInput]=useState(""),[op,setOp]=useState("stats");
  const [result,setResult]=useState<{text:string;stats:Stats}>();
  return <>
    <div className="tool-split">
      <Editor label="Исходный текст" value={input} change={value=>{setInput(value);setResult(undefined);}}/>
      <Editor label="Результат текста" value={result?.text??""} readOnly/>
    </div>
    <Controls><label className="tool-inline">Операция<select value={op} onChange={e=>setOp(e.target.value)}>
      {textOptions.map(([key,label])=><option value={key} key={key}>{label}</option>)}
    </select></label>
      <button type="button" className="nexus-button" disabled={action.pending} onClick={()=>void action.run(async()=>setResult(await work({tool:"text",input,operation:op})))}>Применить</button>
    </Controls>
    {result&&<p className="tool-feedback">Кодовых точек {result.stats.chars} · слов {result.stats.words} · строк {result.stats.lines} · UTF‑8 {result.stats.bytes} Б</p>}
    <OutputButtons value={result?.text} swap={result?()=>{setInput(result.text);setResult(undefined);}:undefined} clear={()=>{setInput("");setResult(undefined);}}/>
    <Feedback {...action}/>
  </>;
}
