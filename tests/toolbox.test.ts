import test from "node:test";
import assert from "node:assert/strict";
import { passwords, cleanUrl, qrPayload, uuid, validateUuid } from "../src/lib/toolbox/privacy.ts";
import { decodeBase64, encodeBase64, decodeHex, encodeHex, radix, readUtf8, textStats, transformText, utf8 } from "../src/lib/toolbox/converters.ts";
import { compareJson, parseJson, searchJson, writeJson } from "../src/lib/toolbox/json.ts";
import { convertTime } from "../src/lib/toolbox/time.ts";

test("passwords use all chosen groups and honor exclusions without biasing accepted candidates",()=>{
  const generated=passwords({length:16,count:20,groups:["upper","lower","numbers","special"],similar:true,excluded:"Aa"});
  for(const s of generated.values) {
    assert.equal(s.length,16);assert.match(s,/[A-Z]/);assert.match(s,/[a-z]/);assert.match(s,/[0-9]/);assert.match(s,/[^a-z0-9]/i);
    assert.doesNotMatch(s,/[AaO0oIl1i|!]/);
  }
  const exact=passwords({length:4,count:1,groups:["numbers"],similar:false,excluded:"01234567"});
  assert.equal(exact.combinations,"16");assert.equal(exact.entropy,4);
  const narrow=passwords({length:4,count:16,groups:["upper","lower","numbers"],similar:false,
    excluded:"BCDEFGHIJKLMNOPQRSTUVWXYZbcdefghijklmnopqrstuvwxyz"});
  assert.equal(narrow.combinations,"1440");
  assert.ok(narrow.values.every(value=>value.includes("A")&&value.includes("a")&&/\d/.test(value)));
  assert.throws(()=>passwords({length:3,count:1,groups:["numbers"],similar:false,excluded:""}));
  assert.throws(()=>passwords({length:4,count:1,groups:["numbers"],similar:false,excluded:"0123456789"}));
});

test("URL cleaning preserves spelling, duplicate parameters, fragments and signed links",()=>{
  const original="https://example.com/a?real=x%2By&%75tm_source=one&real=%20&fbclid=2#x";
  assert.equal(cleanUrl(original).url,"https://example.com/a?real=x%2By&real=%20#x");
  assert.equal(cleanUrl(original,[3]).url,"https://example.com/a?real=x%2By&%75tm_source=one&real=%20#x");
  const signed="https://example.com/a?utm_source=x&X-Amz-Signature=y&keep=z";
  assert.equal(cleanUrl(signed).url,signed);assert.equal(cleanUrl(signed).locked,true);
  assert.throws(()=>cleanUrl("file:///C:/fixture"));
});

test("QR payloads escape Wi-Fi, vCard and mail fields without interpreting HTML",()=>{
  assert.equal(qrPayload("wifi",{ssid:"Привет;A:B",password:'p\\ass,"',hidden:"true"}),'WIFI:T:WPA;S:Привет\\;A\\:B;P:p\\\\ass\\,\\";H:true;;');
  assert.equal(qrPayload("wifi",{ssid:"cafe",auth:"nopass"}),'WIFI:T:nopass;S:"cafe";;');
  assert.match(qrPayload("contact",{name:"Иван; Ив, A"}),/FN:Иван\\; Ив\\, A/);
  assert.match(qrPayload("email",{email:"a+b@example.org",subject:"A & B"}),/^mailto:a%2Bb@example.org\?subject=A%20%26%20B/);
  assert.throws(()=>qrPayload("url",{text:"javascript:void 0"}));
});

test("lossless JSON preserves duplicates, key escapes and large numeric literals",()=>{
  const input='{"a":90071992547409931231,"\\u0061":[null,false,1e9000,"😀"],"x":{}}';
  const parsed=parseJson(input);
  assert.equal(parsed.repeats,1);assert.equal(writeJson(parsed.root),input);
  assert.match(writeJson(parsed.root,4),/90071992547409931231/);
  assert.equal(searchJson(parsed.root,"😀")[0].path,"/a/3");
  assert.throws(()=>parseJson('{\n"x": [1,]}'),/Строка 2, позиция/);
  assert.throws(()=>parseJson("[".repeat(70)+"0"+"]".repeat(70)),/вложенности/);
  assert.throws(()=>parseJson(" ".repeat(1024*1024+1)),/1 МиБ/);
});

test("JSON comparison distinguishes value types and ordered arrays without rounding",()=>{
  assert.equal(compareJson('{"a":1.0,"b":2}','{"b":2,"a":1e0}',true).total,0);
  assert.equal(compareJson('{"a":1.0,"b":2}','{"b":2,"a":1e0}',false).changes[0].kind,"order");
  const changes=compareJson('{"a/b":[1,2],"n":90071992547409939,"del":false}','{"a/b":[2,"1"],"n":90071992547409938,"add":null}',true);
  assert.equal(changes.total,5);
  assert.ok(changes.changes.some(item=>item.path==="/a~1b/1"&&item.kind==="type"));
  assert.equal(compareJson('{"x":1,"x":2}','{"x":2}',true).ambiguous,true);
});

test("base64 variants and exact binary preservation",()=>{
  const input=new Uint8Array([0xfb,0xff,0xf0,0xab]);
  assert.equal(encodeBase64(input,false,true),"+//wqw==");assert.equal(encodeBase64(input,true,false),"-__wqw");
  assert.deepEqual(decodeBase64("-__wqw",true,false),input);
  assert.throws(()=>decodeBase64("+//wqw",false,true));
  assert.throws(()=>decodeBase64("Zh==",false,true));
  assert.throws(()=>readUtf8(input));
  assert.throws(()=>utf8("\ud800"));
});

test("HEX handles raw bytes, numeric bases and Unicode",()=>{
  const input=utf8("Aé🙂");
  assert.deepEqual(decodeHex(encodeHex(input,true,":",true)),input);
  assert.throws(()=>decodeHex("A:B0"));assert.throws(()=>decodeHex("aZ"));
  assert.equal(radix("90071992547409931231",10,16,true,true),"0x4E200000000002BDF");
  assert.equal(radix("-0b1101",2,10),"-13");
});

test("UUID versions set correct variant and v7 timestamp",()=>{
  const a=uuid(4,true,true),b=uuid(7,false,false,0x0123456789ab);
  assert.equal(validateUuid(a)?.version,4);assert.equal(validateUuid(b)?.version,7);
  assert.equal(b.slice(0,12),"0123456789ab");assert.match(b[16],/[89ab]/);
  assert.equal(validateUuid("x"),null);assert.equal(validateUuid("0".repeat(32))?.variant,"Nil");
});

test("timestamp units and DST folds and gaps stay distinct",()=>{
  assert.equal(convertTime("-0.123","seconds","UTC","UTC").values[0].iso,"1969-12-31T23:59:59.877Z");
  assert.equal(convertTime("1000","milliseconds","UTC","UTC").values[0].seconds,"1");
  assert.equal(convertTime("2026-12-03T18:30:00+05:00","iso","UTC","UTC").values[0].iso,"2026-12-03T13:30:00.000Z");
  assert.equal(convertTime("2026-03-08T02:30","wall","America/New_York","UTC").values.length,0);
  assert.equal(convertTime("2026-11-01T01:30","wall","America/New_York","UTC").values.length,2);
  assert.throws(()=>convertTime("2026-02-30T01:00","wall","UTC","UTC"));
});

test("text transformations and Unicode counts are explicit",()=>{
  assert.deepEqual(textStats("а🙂 б\r\nё"), {chars:7,words:3,lines:2,bytes:13});
  assert.equal(transformText(" b \t \r\n\r\n b ","spaces"),"b\n\nb");
  assert.equal(transformText("б\r\nа\r\nб","unique"),"б\nа");
  assert.equal(transformText("a\nb\r\nc\rd","crlf"),"a\r\nb\r\nc\r\nd");
});

test("vCard validates single contact fields and preserves Unicode names", () => {
  const value = qrPayload("contact", { name: "Иван; 李", phone: "+7 (701) 234-56-78", email: "user+tag@пример.орг" });
  assert.deepEqual(value.split("\r\n").filter(row => /^(FN|TEL|EMAIL):/.test(row)),
    ["FN:Иван\\; 李", "TEL:+77012345678", "EMAIL:user+tag@пример.орг"]);
  for (const phone of ["123\n456", "123\r", "123\u2028456", "abc", "++123", "123;456"]) {
    assert.throws(() => qrPayload("contact", { name: "Тест", phone }));
  }
  for (const email of ["a@example.org\n", "a@example.org\nb@example.org", "a@bad_domain.org", "a..b@example.org", "A <a@example.org>"]) {
    assert.throws(() => qrPayload("contact", { name: "Тест", email }));
  }
});
