import { decodeBase64, decodeHex, encodeBase64, encodeHex, readUtf8, textStats, transformText, utf8 } from "./converters";
import { compareJson, parseJson, searchJson, writeJson } from "./json";

export type Request =
  | { tool:"json"; input:string; indent:number|string }
  | { tool:"json_search"; input:string; query:string }
  | { tool:"json_compare"; left:string; right:string; ignoreOrder:boolean }
  | { tool:"text"; input:string; operation:string }
  | { tool:"codec"; codec:"base64"|"hex"; input:string; file?:ArrayBuffer; decode:boolean; url:boolean; padding:boolean; upper:boolean; separator:string; prefix:boolean };

function work(data:Request) {
  switch(data.tool) {
    case "json": {
      const parsed=parseJson(data.input);
      const text=writeJson(parsed.root,data.indent);
      if(new TextEncoder().encode(text).length>8*1024*1024) throw new Error("Результат превышает 8 МиБ UTF‑8.");
      return {...parsed,text};
    }
    case "json_search": return searchJson(parseJson(data.input).root,data.query);
    case "json_compare": return compareJson(data.left,data.right,data.ignoreOrder);
    case "text": return {text:transformText(data.input,data.operation),stats:textStats(data.input)};
    case "codec": {
      if(data.decode) {
        const bytes=data.codec==="base64"?decodeBase64(data.input,data.url,data.padding):decodeHex(data.input);
        try {return {text:readUtf8(bytes),size:bytes.length,bytes,binary:false};}
        catch {return {text:"",size:bytes.length,bytes,binary:true};}
      }
      const bytes=data.file?new Uint8Array(data.file):utf8(data.input);
      const text=data.codec==="base64"?encodeBase64(bytes,data.url,data.padding):encodeHex(bytes,data.upper,data.separator,data.prefix);
      return {text,size:bytes.length,binary:false};
    }
  }
}
self.onmessage=(event:MessageEvent<Request>)=>{
  try{self.postMessage({value:work(event.data)});}
  catch(error){self.postMessage({error:error instanceof Error?error.message:"Преобразование не выполнено."});}
};
