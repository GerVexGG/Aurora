import test from "node:test";
import assert from "node:assert/strict";
import { contrast, defaults, effectiveMotion, normalizeAppearance, readAppearance, readableAccent, resolveTheme, themes, writeAppearance } from "../src/lib/auroraAppearance.ts";
import { searchTools, tools, glossary } from "../src/lib/toolDirectory.ts";
import { reportDraft, reportKinds, reportSettings } from "../src/lib/reportPreferences.ts";

const memory=()=>{
  const data=new Map<string,string>();
  return {getItem:(key:string)=>data.get(key)??null,setItem:(key:string,value:string)=>{data.set(key,value);}};
};

test("all six theme palettes and arbitrary accents meet readable-on-surface contrast",()=>{
  assert.deepEqual(Object.values(themes).map(theme=>theme.label),["Aurora Original","Obsidian","Emerald","Amethyst","Crimson","Arctic"]);
  for (const theme of Object.values(themes)){
    const surfaces=[theme.bg,theme.sidebar,theme.chrome,theme.surface,theme.raised];
    for (const surface of surfaces) {
      assert.ok(contrast(theme.text,surface)>=4.5,theme.label);
      assert.ok(contrast(theme.muted,surface)>=4.5,theme.label+" muted");
    }
    for (const color of ["#000000","#ffffff","#33bb77","#ac4f81",theme.accent]){
      const safe=readableAccent(color,surfaces,theme.light);
      assert.ok(surfaces.every(surface=>contrast(safe,surface)>=4.5),theme.label+" "+color);
    }
  }
  for(const value of ["#fff","red","url()","javascript:","112233",42])assert.equal(normalizeAppearance({accent:value}).accent,null);
  assert.equal(normalizeAppearance({accent:"#C0FfEe"}).accent,"#c0ffee");
});

test("legacy Effects migrates and the reset survives a new session",()=>{
  const storage=memory();
  storage.setItem("aurora.appearance.effects","reduced");
  assert.equal(readAppearance(storage).effects,"reduced");
  storage.setItem("aurora.appearance.v1","}");
  assert.equal(readAppearance(storage).theme,"aurora");
  const mixed=normalizeAppearance({...defaults,theme:"emerald",accent:"#bbff66",motion:"disabled",intensity:200,opacity:1,
    closedGroups:["system","system","network","<script>"],sidebar:"collapsed"});
  assert.deepEqual([mixed.intensity,mixed.opacity,mixed.closedGroups],[100,88,["system","network"]]);
  writeAppearance(storage,mixed);
  assert.deepEqual(readAppearance(storage),mixed);
  writeAppearance(storage,defaults);
  assert.deepEqual(readAppearance(storage),defaults);
});

test("system appearance and reduced motion resolve without changing saved intentions",()=>{
  const follow=normalizeAppearance({system:true,theme:"amethyst",motion:"full"});
  assert.equal(resolveTheme(follow,true),"arctic");
  assert.equal(resolveTheme(follow,false),"amethyst");
  assert.equal(resolveTheme(normalizeAppearance({system:true,theme:"arctic"}),false),"aurora");
  assert.equal(effectiveMotion("full",true),"reduced");
  assert.equal(effectiveMotion("disabled",true),"disabled");
  assert.equal(effectiveMotion("full",false),"full");
  assert.equal(effectiveMotion("reduced",false),"reduced");
});

test("local tool search recognizes domain terms in Russian and English and emits typed destinations",()=>{
  for(const [query,id] of [["Проверить DNS","network.dns"],["find duplicate","storage.duplicates"],["SMART","hardware.smart"],
    ["ГЕНЕРАТОР ПАРОЛЕЙ","toolbox.password"],["Сравнить JSON","toolbox.json_compare"],["Температура процессора","hardware.cpu"],
    ["packet loss","network.quality"],["диагностика компьютера","diagnostics.quick"],["Автоэкспорт отчётов","settings.reports"]]){
    assert.ok(searchTools(tools,query).some(entry=>entry.id===id),query);
  }
  assert.equal(searchTools(tools,"powershell -Command bogus").length,0);
  assert.deepEqual(tools.find(tool=>tool.id==="hardware.pcie")?.destination,{tab:"diagnostics",pane:"graphics"});
  assert.deepEqual(tools.find(tool=>tool.id==="toolbox.json_compare")?.destination,{tab:"toolbox",pane:"json_compare"});
  assert.equal(tools.filter(tool=>tool.destination.tab==="toolbox").length,12);
  assert.equal(new Set(tools.map(tool=>tool.id)).size,tools.length);
  for(const tool of tools){
    for(const key of ["purpose","source","interpretation","permissions","limits","impact","export"] as const)assert.ok(tool[key].length,tool.id+" "+key);
    for(const id of tool.related)assert.ok(tools.some(item=>item.id===id),id);
  }
  assert.equal(glossary.length,18);
});

test("auto-export is off by default, migrates existing preferences and validates selections and quotas",()=>{
  const original=reportDraft(null);
  assert.equal(reportSettings(original),null);
  const directory="C:/Reports";
  assert.equal(reportDraft({directory,format:"csv"}).kinds.length,reportKinds.length);
  const enabled={...original,enabled:true,directory};
  assert.deepEqual(reportSettings(enabled),{directory,format:"json",kinds:["unified_diagnostics"],max_files:100,max_total_mib:64});
  assert.throws(()=>reportSettings({...enabled,kinds:[]}));
  assert.throws(()=>reportSettings({...enabled,maxMib:257}));
  assert.throws(()=>reportSettings({...enabled,maxFiles:0}));
  assert.throws(()=>reportSettings({...enabled,directory:""}));
});
