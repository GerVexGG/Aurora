export type TimeSource="seconds"|"milliseconds"|"iso"|"wall";
const pattern=/^(\d{4})-(\d\d)-(\d\d)[T ](\d\d):(\d\d)(?::(\d\d)(?:\.(\d{1,3}))?)?(Z|[+-]\d\d:\d\d)?$/i;
function fields(raw:string) {
  const match=pattern.exec(raw);
  if(!match) throw new Error("Введите дату в формате ГГГГ-ММ-ДДTчч:мм[:сс[.мс]].");
  const [,y,m,d,h,min,s="0",ms="0",zone]=match;
  const date=new Date(0);
  date.setUTCFullYear(+y,+m-1,+d);
  date.setUTCHours(+h,+min,+s,+ms.padEnd(3,"0"));
  if(+y<1||date.getUTCFullYear()!==+y||date.getUTCMonth()!==+m-1||date.getUTCDate()!==+d||
      date.getUTCHours()!==+h||date.getUTCMinutes()!==+min||date.getUTCSeconds()!==+s) throw new Error("Некорректная календарная дата.");
  return {at:date.getTime(),offset:zone};
}
function formatter(zone:string) {
  return new Intl.DateTimeFormat("en-CA",{timeZone:zone,calendar:"iso8601",numberingSystem:"latn",hourCycle:"h23",
    year:"numeric",month:"2-digit",day:"2-digit",hour:"2-digit",minute:"2-digit",second:"2-digit",timeZoneName:"longOffset"});
}
function offset(format:Intl.DateTimeFormat,at:number) {
  const zone=format.formatToParts(at).find(p=>p.type==="timeZoneName")?.value;
  if(zone==="GMT") return 0;
  const match=/^GMT([+-])(\d\d):(\d\d)(?::(\d\d))?$/.exec(zone??"");
  if(!match) throw new Error("Часовой пояс не предоставил смещение.");
  return (match[1]==="-"?-1:1)*((+match[2]*60 + +match[3])*60 + +(match[4]??0))*1000;
}
function zoneInstant(at:number,zone:string) {
  const format=formatter(zone);
  const offsets=new Set<number>();
  for(let hours=-48;hours<=48;hours+=4) offsets.add(offset(format,at+hours*3600_000));
  return [...offsets].map(o=>at-o).filter(actual=>actual+offset(format,actual)===at).sort((a,b)=>a-b);
}
export function convertTime(value:string,source:TimeSource,zone:string,local=Intl.DateTimeFormat().resolvedOptions().timeZone) {
  const raw=value.trim();
  if(raw.length>80||zone.length>100) throw new Error("Слишком длинное значение даты или часового пояса.");
  const timeZone=zone.trim()||local;
  let candidates:number[];
  if(source==="seconds"||source==="milliseconds") {
    if(!(source==="seconds"?/^[+-]?\d+(?:\.\d{1,3})?$/ : /^[+-]?\d+$/).test(raw)) throw new Error("Введите Unix Timestamp в выбранных единицах.");
    const negative=raw.startsWith("-");
    const [whole,fraction=""]=raw.replace(/^[+-]/,"").split(".");
    const absolute=source==="seconds"?BigInt(whole)*1000n+BigInt(fraction.padEnd(3,"0")):BigInt(whole);
    const value=Number(negative?-absolute:absolute);
    if(!Number.isSafeInteger(value)) throw new Error("Метка превышает диапазон точного представления.");
    candidates=[value];
  } else {
    const result=fields(raw);
    if(source==="wall") {
      if(result.offset) throw new Error("Для локальной даты уберите суффикс UTC или смещение.");
      candidates=zoneInstant(result.at,timeZone);
    } else {
      const suffix=result.offset;
      if(!suffix) throw new Error("Для ISO 8601 обязательно укажите Z или смещение ±чч:мм.");
      let delta=0;
      if(suffix.toUpperCase()!=="Z") {
        const h=Number(suffix.slice(1,3)), m=Number(suffix.slice(4,6));
        if(h>23||m>59) throw new Error("Некорректное смещение часового пояса.");
        delta=(suffix[0]==="-"?-1:1)*(h*60+m)*60_000;
      }
      candidates=[result.at-delta];
    }
  }
  const chosen=formatter(timeZone), system=formatter(local);
  return {warning:candidates.length===0?"Такого местного времени нет из-за перевода часов.":candidates.length>1?"Местное время неоднозначно. Показаны оба возможных момента.":"",
    values:candidates.map(at=>{
      const date=new Date(at);
      if(!Number.isFinite(date.getTime())||date.getUTCFullYear()<1||date.getUTCFullYear()>9999) throw new Error("Допустимый диапазон UTC — годы 0001–9999.");
      const fraction=Math.abs(at)%1000;
      const seconds=(at<0?"-":"")+Math.floor(Math.abs(at)/1000)+(fraction?"."+String(fraction).padStart(3,"0"):"");
      return {ms:String(at),seconds,iso:date.toISOString(),local:system.format(date),zone:chosen.format(date)};
    })};
}
