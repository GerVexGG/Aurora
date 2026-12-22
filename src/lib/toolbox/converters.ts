export const FILE_MAX = 2 * 1024 * 1024;
export const ENCODED_MAX = 6 * 1024 * 1024;
export function readUtf8(bytes: Uint8Array) {
  return new TextDecoder("utf-8",{fatal:true,ignoreBOM:true}).decode(bytes);
}
export function utf8(value:string) {
  if (value.length>FILE_MAX) throw new Error("Исходные данные превышают 2 МиБ.");
  if (/[\uD800-\uDFFF]/u.test(value)) throw new Error("Исходный текст содержит непарный UTF‑16 суррогат.");
  const bytes=new TextEncoder().encode(value);
  if (bytes.length>FILE_MAX) throw new Error("Исходные данные превышают 2 МиБ UTF‑8.");
  return bytes;
}
export function encodeBase64(bytes:Uint8Array,url:boolean,padding:boolean) {
  if(bytes.length>FILE_MAX) throw new Error("Лимит файла — 2 МиБ.");
  const chars:string[]=[];
  for(let offset=0;offset<bytes.length;offset+=16_384) chars.push(String.fromCharCode(...bytes.subarray(offset,offset+16_384)));
  let value=btoa(chars.join(""));
  if(url) value=value.replace(/\+/g,"-").replace(/\//g,"_");
  return padding?value:value.replace(/=+$/,"");
}
export function decodeBase64(raw:string,url:boolean,padding:boolean) {
  if(raw.length>ENCODED_MAX) throw new Error("Слишком большой Base64.");
  const clean=raw.replace(/[ \t\r\n]/g,"");
  const alphabet=url?/^[\w-]*={0,2}$/:/^[A-Za-z0-9+/]*={0,2}$/;
  if(!alphabet.test(clean)||(!padding&&clean.includes("="))||(padding&&clean.length%4!==0)||clean.replace(/=+$/,"").length%4===1) throw new Error("Некорректный алфавит, длина или padding Base64.");
  const normalized=url?clean.replace(/-/g,"+").replace(/_/g,"/"):clean;
  const decoded=atob(normalized);
  if(decoded.length>FILE_MAX) throw new Error("Результат превышает 2 МиБ.");
  const bytes=Uint8Array.from(decoded,s=>s.charCodeAt(0));
  if(encodeBase64(bytes,url,padding)!==clean) throw new Error("Неканонический Base64 или неверный padding.");
  return bytes;
}
const hexTable=Array.from({length:256},(_,v)=>v.toString(16).padStart(2,"0"));
export function encodeHex(bytes:Uint8Array,uppercase=false,separator="",prefix=false) {
  if(bytes.length>FILE_MAX) throw new Error("Лимит файла — 2 МиБ.");
  const result=Array.from(bytes,b=>uppercase?hexTable[b].toUpperCase():hexTable[b]).join(separator);
  return prefix&&result?"0x"+result:result;
}
export function decodeHex(raw:string) {
  if(raw.length>ENCODED_MAX+2) throw new Error("Слишком большой HEX.");
  const trimmed=raw.trim();
  const clean=trimmed.replace(/^0x/i,"");
  if(!clean && trimmed) throw new Error("После префикса 0x ожидаются HEX-цифры.");
  if(!/^(?:[0-9a-f]{2})*(?:[ \t\r\n:-]+(?:[0-9a-f]{2})+)*$/i.test(clean)) throw new Error("Ожидаются пары HEX-цифр; разделители допускаются между байтами.");
  const hex=clean.replace(/[ \t\r\n:-]+/g,"");
  if(hex.length>FILE_MAX*2) throw new Error("Результат превышает 2 МиБ.");
  const bytes=new Uint8Array(hex.length/2);
  for(let i=0;i<bytes.length;i++) bytes[i]=parseInt(hex.slice(i*2,i*2+2),16);
  return bytes;
}
export function radix(raw:string,source:2|10|16,target:2|10|16,uppercase=false,prefix=false) {
  if(raw.length>4200) throw new Error("Лимит числа — 4096 цифр.");
  const value=raw.trim();
  const {1: sign,2: rest}=/^([+-]?)(.*)$/.exec(value)??[];
  const digits=rest?.replace(source===16?/^0x/i:source===2?/^0b/i:/a^/,"");
  if(!digits||digits.length>4096||!(source===16?/^[0-9a-f]+$/i:source===2?/^[01]+$/:/^\d+$/).test(digits)) throw new Error("Некорректное число или превышен лимит 4096 цифр.");
  const number=BigInt((source===16?"0x":source===2?"0b":"")+digits);
  let encoded=number.toString(target);
  if(uppercase) encoded=encoded.toUpperCase();
  return (sign==="-"&&number!==0n?"-":"")+(prefix&&target!==10?(target===16?"0x":"0b"):"")+encoded;
}

export function textStats(text:string) {
  const locale = Intl as typeof Intl & {Segmenter:new (locale:string,options:{granularity:string})=>{
    segment(input:string):Iterable<{isWordLike?:boolean}>
  }};
  let words=0;
  if (locale.Segmenter) {
    for(const piece of new locale.Segmenter("ru",{granularity:"word"}).segment(text)) if (piece.isWordLike) words++;
  } else words=(text.match(/[\p{L}\p{N}][\p{L}\p{M}\p{N}]*/gu)??[]).length;
  let chars=0;
  for(const _ of text) chars++;
  return {chars,words,lines:text?text.split(/\r\n|\r|\n/).length:0,bytes:utf8(text).length};
}
export function transformText(text:string,operation:string) {
  utf8(text);
  if(operation==="upper") return text.toUpperCase();
  if(operation==="lower") return text.toLowerCase();
  if(operation==="lf") return text.replace(/\r\n?/g,"\n");
  if(operation==="crlf") return text.replace(/\r\n?|\n/g,"\r\n");
  const lines=text.split(/\r\n|\n|\r/);
  if(operation==="spaces") return lines.map(line=>line.replace(/[^\S\r\n]+/gu," ").trim()).join("\n");
  if(operation==="empty") return lines.filter(line=>line.trim()).join("\n");
  if(operation==="unique") return [...new Set(lines)].join("\n");
  if(operation==="sort") return lines.sort(new Intl.Collator("ru").compare).join("\n");
  return text;
}
