const groups = {
  upper: "ABCDEFGHIJKLMNOPQRSTUVWXYZ", lower: "abcdefghijklmnopqrstuvwxyz", numbers: "0123456789", special: "!@#$%^&*()-_=+[]{}:,.?",
};
export type CharacterGroup = keyof typeof groups;
export interface PasswordOptions { length: number; count: number; groups: CharacterGroup[]; similar: boolean; excluded: string }

export function passwords(options: PasswordOptions) {
  const { length, count, similar, excluded } = options;
  const selected = [...new Set(options.groups)];
  if (!Number.isInteger(length) || length < 4 || length > 128 || !Number.isInteger(count) || count < 1 || count > 32 ||
      !selected.length || selected.some(key => !Object.prototype.hasOwnProperty.call(groups,key)) || excluded.length > 256) {
    throw new Error("Выберите группы символов, длину от 4 до 128 и количество от 1 до 32.");
  }
  const exclusions = new Set(excluded + (similar ? "O0oIl1i|!" : ""));
  const pools = selected.map(key => [...groups[key]].filter(c => !exclusions.has(c)));
  if (pools.some(pool => pool.length === 0)) throw new Error("После исключений одна из выбранных групп пуста.");
  const alphabet = pools.flat();
  // Count valid suffixes for each set of still-required groups.
  const all = (1 << pools.length) - 1;
  const ways: bigint[][] = [Array.from({ length: all + 1 }, (_, mask) => mask ? 0n : 1n)];
  for (let remaining = 1; remaining <= length; remaining++) {
    ways.push(Array.from({ length: all + 1 }, (_, mask) => pools.reduce((total, group, index) =>
      total + BigInt(group.length) * ways[remaining - 1][mask & ~(1 << index)], 0n)));
  }
  const combinations = ways[length][all];
  const random = new Uint8Array(128);
  function uniform(limit: bigint) {
    if (limit === 1n) return 0n;
    const bits = (limit - 1n).toString(2).length;
    const bytes = random.subarray(0, Math.ceil(bits / 8));
    const mask = (1n << BigInt(bits)) - 1n;
    for (;;) {
      crypto.getRandomValues(bytes);
      let n = 0n;
      for (const byte of bytes) n = (n << 8n) | BigInt(byte);
      n &= mask;
      if (n < limit) return n;
    }
  }
  const values: string[] = [];
  try {
    for (let i = 0; i < count; i++) {
      let rank = uniform(combinations), needed = all;
      let value = "";
      for (let remaining = length - 1; remaining >= 0; remaining--) {
        for (const [index, pool] of pools.entries()) {
          const next = needed & ~(1 << index);
          const suffixes = ways[remaining][next];
          const span = BigInt(pool.length) * suffixes;
          if (rank >= span) { rank -= span; continue; }
          value += pool[Number(rank / suffixes)];
          rank %= suffixes;
          needed = next;
          break;
        }
      }
      values.push(value);
    }
  } finally { random.fill(0); }
  return { values, combinations: combinations.toString(), entropy: Math.log2(Number(combinations)), alphabet: alphabet.length };
}

const track = new Set(["utm_source","utm_medium","utm_campaign","utm_content","utm_term","utm_id","utm_source_platform","utm_creative_format","utm_marketing_tactic",
  "fbclid","gclid","dclid","gbraid","wbraid","msclkid","ttclid","twclid","igshid","mc_cid","mc_eid","yclid","_hsenc","_hsmi","mkt_tok"]);
const signed = /^(?:sig|signature|signed|hmac|oauth.*|access_token|token|auth.*|expires|policy|key-pair-id|x-amz-.*|x-goog-.*|x-ms-.*|sastoken)$/i;
export function cleanUrl(input: string, remove?: number[]) {
  if (input.length > 16_384) throw new Error("Лимит URL — 16 384 символа.");
  const value = input.trim();
  if (/[\x00-\x20\x7f\\]/u.test(value)) throw new Error("Пробелы внутри URL должны быть закодированы.");
  let url: URL;
  try { url = new URL(value); } catch { throw new Error("Введите полный URL с http:// или https://."); }
  if (!/^https?:\/\//i.test(value)) throw new Error("Поддерживаются HTTP и HTTPS.");
  const hashAt = value.indexOf("#");
  const body = hashAt < 0 ? value : value.slice(0, hashAt);
  const fragment = hashAt < 0 ? "" : value.slice(hashAt);
  const at = body.indexOf("?");
  if (at < 0) return { url: value, items: [], locked: false };
  const parts = body.slice(at + 1).split("&");
  const keys = parts.map(part => {
    const key = part.split("=",1)[0];
    try { return decodeURIComponent(key.replace(/\+/g," ")); } catch { return key; }
  });
  const azureSignature = keys.includes("sv") && keys.some(k => ["se","sp","sr"].includes(k));
  const locked = keys.some(key => signed.test(key)) || azureSignature || Boolean(url.username || url.password);
  const selection = remove && new Set(remove);
  const items = keys.map((key,index) => {
    const known = track.has(key.toLowerCase());
    return { key, index, allowed: known && !locked, removed: known && !locked && (!selection || selection.has(index)),
      reason: locked ? "Возможна подпись или авторизация ссылки." : known ? "Известный параметр отслеживания." : "Параметр сохранён." };
  });
  const kept = parts.filter((_,index)=>!items[index].removed);
  const output = items.some(item=>item.removed) ? body.slice(0,at)+(kept.length?"?"+kept.join("&"):"")+fragment : value;
  return { url: output, items, locked };
}

const qrEscape = (value: string) => value.replace(/[\\;,:"]/g, "\\$&");
const vcardEscape = (value: string) => value.replace(/\\/g,"\\\\").replace(/\r\n|\r|\n/g,"\\n").replace(/[;,]/g,"\\$&");
function urlInput(value: string) {
  if (/[\x00-\x20\x7f\\]/u.test(value) || !/^https?:\/\//i.test(value)) throw new Error("Введите полный HTTP(S) URL.");
  try { new URL(value); } catch { throw new Error("Некорректный URL."); }
  return value;
}
const contactLine = /[\p{Cc}\p{Cf}\u2028\u2029]/u;

function contactPhone(input: string) {
  if (contactLine.test(input) || !/^[+\d(). -]*$/.test(input)) {
    throw new Error("Укажите один телефон в международном или местном формате.");
  }
  const phone = input.replace(/[(). -]/g, "");
  if (input.trim() && !/^\+?\d{3,15}$/.test(phone)) {
    throw new Error("Телефон должен содержать от 3 до 15 цифр.");
  }
  return phone;
}

function contactEmail(input: string) {
  if (contactLine.test(input)) throw new Error("Укажите один адрес электронной почты в одной строке.");
  const email = input.trim();
  if (!email) return "";
  const [local, domain, ...extra] = email.split("@");
  const atom = /^[\p{L}\p{N}\p{M}!#$%&'*+\-/=?^_`{|}~]+$/u;
  const label = /^[\p{L}\p{N}](?:[\p{L}\p{M}\p{N}-]*[\p{L}\p{M}\p{N}])?$/u;
  if (email.length > 254 || local.length > 64 || !domain || extra.length ||
      !local.split(".").every(part => atom.test(part)) ||
      !domain.split(".").every(part => part.length <= 63 && label.test(part))) {
    throw new Error("Укажите один адрес электронной почты без имени получателя.");
  }
  return email;
}

export type QrType = "text"|"url"|"wifi"|"email"|"contact";
export function qrPayload(type: QrType, fields: Record<string,string>) {
  const text=fields.text ?? "", ssid=fields.ssid ?? "", password=fields.password ?? "", auth=fields.auth ?? "WPA";
  const email=fields.email?.trim() ?? "", name=fields.name?.trim() ?? "";
  if (type === "url") return urlInput(text.trim());
  if (type === "wifi") {
    if (!ssid || /[\r\n\0]/.test(ssid+password) || !["WPA","WEP","nopass"].includes(auth) || (auth !== "nopass" && !password)) throw new Error("Укажите имя сети и пароль для выбранного режима.");
    const escapedSsid=qrEscape(ssid), escapedPassword=qrEscape(password);
    const field=(value:string)=>/^(?:[0-9A-F]{2})+$/i.test(value)?'"'+value+'"':value;
    return "WIFI:T:"+auth+";S:"+field(escapedSsid)+";"+(auth==="nopass"?"":"P:"+field(escapedPassword)+";")+(fields.hidden==="true"?"H:true;":"")+";";
  }
  if (type === "email") {
    if (!/^[^\s@?&#]+@[^\s@?&#]+$/.test(email)) throw new Error("Укажите один адрес электронной почты.");
    return "mailto:"+encodeURIComponent(email).replace(/%40/g,"@")+"?subject="+encodeURIComponent(fields.subject??"")+"&body="+encodeURIComponent(text);
  }
  if (type === "contact") {
    if (!name || /[\x00-\x08\x0b-\x1f]/.test(name)) throw new Error("Укажите имя контакта.");
    const phone = contactPhone(fields.phone ?? "");
    const address = contactEmail(fields.email ?? "");
    return ["BEGIN:VCARD","VERSION:3.0","N:"+vcardEscape(name)+";;;;","FN:"+vcardEscape(name),phone&&"TEL:"+phone,
      address&&"EMAIL:"+address,"END:VCARD"].filter(Boolean).join("\r\n");
  }
  return text;
}
export function uuid(version:4|7, uppercase:boolean, hyphens:boolean, time=Date.now()) {
  const bytes=crypto.getRandomValues(new Uint8Array(16));
  if (version===7) {
    if (!Number.isSafeInteger(time)||time<0||time>=2**48) throw new Error("Время вне диапазона UUID v7.");
    let stamp=BigInt(time);
    for (let i=5;i>=0;i--) { bytes[i]=Number(stamp & 255n); stamp >>= 8n; }
  }
  bytes[6]=(bytes[6]&15)|(version<<4);
  bytes[8]=(bytes[8]&63)|128;
  let value=Array.from(bytes,b=>b.toString(16).padStart(2,"0")).join("");
  if (hyphens) value=value.replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/,"$1-$2-$3-$4-$5");
  return uppercase?value.toUpperCase():value;
}
export function validateUuid(raw:string) {
  const value=raw.trim();
  if (!/^(?:[\da-f]{32}|[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12})$/i.test(value)) return null;
  const hex=value.replace(/-/g,"").toLowerCase();
  if (/^(0{32}|f{32})$/.test(hex)) return { variant: hex[0]==="0"?"Nil":"Max", version: null };
  const variant=parseInt(hex[16],16);
  if ((variant & 12)!==8) return { variant:"Зарезервированный вариант",version:null };
  const version=parseInt(hex[12],16);
  return { variant:version>=1&&version<=8?"RFC 9562":"RFC 9562 · зарезервированная версия",version };
}
