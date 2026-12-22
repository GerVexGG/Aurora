export const JSON_MAX = 1024 * 1024;
type Kind = "object"|"array"|"string"|"number"|"boolean"|"null";
export interface Entry { key: string; raw: string; value: Node }
export type Node = { kind: "object"; children: Entry[] } | { kind: "array"; children: Node[] } |
  { kind: Exclude<Kind,"object"|"array">; raw: string };

export function parseJson(source:string) {
  if(source.length>JSON_MAX||new TextEncoder().encode(source).length>JSON_MAX) throw new Error("Лимит JSON — 1 МиБ UTF‑8.");
  if(/[\uD800-\uDFFF]/u.test(source)) throw new Error("JSON содержит непарный UTF‑16 суррогат.");
  if(source.startsWith("\uFEFF")) source=source.slice(1);
  let at=0, nodes=0, repeats=0;
  const warnings:string[]=[];
  const token=/"(?:[^"\\\u0000-\u001f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?|true|false|null/y;
  const white=/[ \t\r\n]*/y;
  function fail(hint:string, position=at):never {
    const lines=source.slice(0,position).split(/\r\n|\r|\n/);
    throw new Error(hint+" Строка "+lines.length+", позиция "+(lines[lines.length-1].length+1)+".");
  }
  function space() { white.lastIndex=at; white.exec(source); at=white.lastIndex; }
  function readToken():string {
    token.lastIndex=at;
    const raw=token.exec(source)?.[0];
    if(!raw) return fail("Ожидается корректное значение JSON.");
    at=token.lastIndex;
    return raw;
  }
  function value(depth:number):Node {
    if(depth>64||++nodes>40_000) fail("Превышен предел вложенности или количества элементов.");
    space();
    const open=source[at];
    if(open==="["||open==="{") {
      at++; space();
      const object=open==="{";
      const close=object?"}":"]";
      const entries:Entry[]=[], children:Node[]=[];
      const seen=new Set<string>();
      if(source[at]===close) {at++; return object?{kind:"object",children:entries}:{kind:"array",children};}
      for(;;) {
        if(object) {
          if(source[at]!=='"') fail("Ожидается ключ в двойных кавычках.");
          const keyAt=at;
          const raw=readToken();
          const key=JSON.parse(raw) as string;
          if(seen.has(key)) {
            repeats++;
            if(warnings.length<20) {
              const line=source.slice(0,keyAt).split(/\r\n|\r|\n/).length;
              warnings.push("Строка "+line+" · "+JSON.stringify(key.slice(0,160)));
            }
          }
          seen.add(key);
          space(); if(source[at++]!==":") fail("Ожидается двоеточие после ключа.",at-1);
          entries.push({key,raw,value:value(depth+1)});
        } else children.push(value(depth+1));
        space();
        const next=source[at++];
        if(next===close) break;
        if(next!==",") fail("Ожидается запятая или закрывающая скобка.",at-1);
        space();
        if(source[at]===close) fail("Завершающая запятая недопустима.");
      }
      return object?{kind:"object",children:entries}:{kind:"array",children};
    }
    const raw=readToken();
    const kind=raw[0]==='"'?"string":raw==="null"?"null":raw==="true"||raw==="false"?"boolean":"number";
    if(kind==="number"&&raw.length>4096) fail("Число превышает предел 4096 символов.",at-raw.length);
    return {kind,raw};
  }
  const root=value(0);
  space();
  if(at!==source.length) fail("После документа обнаружены лишние символы.");
  return {root,warnings,repeats};
}

export function writeJson(root:Node,indent:number|string=0,limit=8*1024*1024) {
  const unit=indent==="\t"?"\t":" ".repeat(typeof indent==="number"?Math.max(0,Math.min(indent,8)):0);
  const parts:string[]=[];
  let size=0;
  function push(value:string) {
    size+=value.length;
    if(size>limit) throw new Error("Отформатированный JSON превышает допустимый размер.");
    parts.push(value);
  }
  const newline=(depth:number) => {if(unit) push("\n"+unit.repeat(depth));};
  function visit(node:Node,depth:number) {
    if(node.kind!=="object"&&node.kind!=="array") {push(node.raw);return;}
    push(node.kind==="object"?"{":"[");
    for(let index=0;index<node.children.length;index++) {
      if(index>0) push(",");
      newline(depth+1);
      if(node.kind==="object") {const child=node.children[index];push(child.raw);push(unit?": ":":");visit(child.value,depth+1);}
      else visit(node.children[index],depth+1);
    }
    if(node.children.length) newline(depth);
    push(node.kind==="object"?"}":"]");
  }
  visit(root,0);return parts.join("");
}

export interface Hit { path: string; key:string; value:Node }
const pointer=(name:string) => name.replace(/~/g,"~0").replace(/\//g,"~1");
export function searchJson(root:Node,raw:string):Hit[] {
  const query=raw.trim().toLocaleLowerCase("ru");
  if(!query) return [];
  const hits:Hit[]=[];
  function visit(value:Node,key:string,path:string) {
    if(hits.length>=100) return;
    const field=value.kind==="string"?JSON.parse(value.raw):value.kind==="object"||value.kind==="array"?"":value.raw;
    if(key.toLocaleLowerCase("ru").includes(query)||String(field).toLocaleLowerCase("ru").includes(query)) hits.push({key,path,value});
    if(value.kind==="object") for(const child of value.children) visit(child.value,child.key,path+"/"+pointer(child.key));
    if(value.kind==="array") value.children.forEach((child,i)=>visit(child,String(i),path+"/"+i));
  }
  visit(root,"","");return hits;
}

const normalizedNumber=(raw:string) => {
  const [coefficient,exponent="0"]=raw.toLowerCase().split("e");
  const unsigned=coefficient.replace(/^-/,"");
  const [whole,fraction=""]=unsigned.split(".");
  const mantissa=(whole+fraction).replace(/^0+/,"");
  if(!mantissa) return "0";
  const digits=mantissa.replace(/0+$/,"");
  const shift=BigInt(exponent)-BigInt(fraction.length)+BigInt(mantissa.length-digits.length);
  return (raw[0]==="-"?"-":"")+digits+"e"+shift;
};

export type ChangeKind = "add"|"remove"|"value"|"type"|"order";
export interface Change { path:string; kind:ChangeKind; before:string|null; after:string|null }
export function compareJson(left:string,right:string,ignoreOrder:boolean) {
  const a=parseJson(left), b=parseJson(right);
  const repeats=a.repeats+b.repeats;
  const changes:Change[]=[];
  let total=0, output=0;
  const clip=(node:Node|undefined) => {
    if(!node) return null;
    try { return writeJson(node,0,800); } catch { return "Значение превышает лимит предпросмотра"; }
  };
  function add(path:string,kind:ChangeKind,first?:Node,second?:Node) {
    total++;
    if(changes.length>=600||output>512*1024) return;
    const before=clip(first), after=clip(second);
    const display=path.length>800?path.slice(0,800)+"…":path;
    output+=display.length+(before?.length??0)+(after?.length??0);
    changes.push({path:display,kind,before,after});
  }
  function visit(path:string,first:Node|undefined,second:Node|undefined) {
    if(!first||!second) {add(path,first?"remove":"add",first,second);return;}
    if(first.kind!==second.kind) {add(path,"type",first,second);return;}
    if(first.kind==="object"&&second.kind==="object") {
      const leftKeys=new Map(first.children.map(c=>[c.key,c.value]));
      const rightKeys=new Map(second.children.map(c=>[c.key,c.value]));
      if(!ignoreOrder) {
        const commonLeft=[...leftKeys.keys()].filter(k=>rightKeys.has(k));
        const commonRight=[...rightKeys.keys()].filter(k=>leftKeys.has(k));
        if(commonLeft.some((key,i)=>key!==commonRight[i])) add(path,"order");
      }
      for(const key of new Set([...leftKeys.keys(),...rightKeys.keys()])) visit(path+"/"+pointer(key),leftKeys.get(key),rightKeys.get(key));
    } else if(first.kind==="array"&&second.kind==="array") {
      for(let i=0;i<Math.max(first.children.length,second.children.length);i++) visit(path+"/"+i,first.children[i],second.children[i]);
    } else if("raw" in first&&"raw" in second) {
      const canonical=(node:typeof first)=>node.kind==="number"?normalizedNumber(node.raw):node.kind==="string"?JSON.parse(node.raw):node.raw;
      if(canonical(first)!==canonical(second)) add(path,"value",first,second);
    }
  }
  if(!repeats) visit("",a.root,b.root);
  return {changes,total,repeats,ambiguous:repeats>0,truncated:total>changes.length};
}
