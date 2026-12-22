export const themes = {
  aurora: { label:"Aurora Original", light:false, bg:"#070b18", sidebar:"#10172c", chrome:"#0d1429", surface:"#111a30", raised:"#1d2945", line:"#293955", text:"#eef4ff", sub:"#c6d4ed", muted:"#a8b8d2", accent:"#69e9f4", secondary:"#b29bff", chart:["#63ecff","#a99efa","#74e3ad"], gradient:["#20385f","#35265b"] },
  obsidian: { label:"Obsidian", light:false, bg:"#101113", sidebar:"#181a1e", chrome:"#15171a", surface:"#202227", raised:"#2d3138", line:"#4a505b", text:"#f5f6f7", sub:"#d6dce4", muted:"#abb3bf", accent:"#c1d2e8", secondary:"#aab8d6", chart:["#91d6f2","#c4b3fd","#8dd9b6"], gradient:["#292f39","#303035"] },
  emerald: { label:"Emerald", light:false, bg:"#061611", sidebar:"#0d231b", chrome:"#0b2017", surface:"#132a20", raised:"#1c382b", line:"#365b48", text:"#eefff6", sub:"#c1e5d3", muted:"#a6c7b6", accent:"#68ebac", secondary:"#c6ec84", chart:["#6ee7b7","#c2ee63","#83bdf5"], gradient:["#184538","#304521"] },
  amethyst: { label:"Amethyst", light:false, bg:"#130d21", sidebar:"#211831", chrome:"#1b142a", surface:"#281e39", raised:"#392b4c", line:"#5e4b75", text:"#fbf2ff", sub:"#e6d3fa", muted:"#c3add7", accent:"#d8b5ff", secondary:"#b5b8ff", chart:["#deabff","#86c8fa","#9bdfbf"], gradient:["#3a245c","#4a2c60"] },
  crimson: { label:"Crimson", light:false, bg:"#1b1015", sidebar:"#2a1820", chrome:"#24141d", surface:"#321d28", raised:"#432835", line:"#674454", text:"#fff2f5", sub:"#f2d4df", muted:"#d5afbe", accent:"#ff9eb5", secondary:"#e8a9dd", chart:["#ffabbf","#93def1","#d8b9ff"], gradient:["#502433","#46253e"] },
  arctic: { label:"Arctic", light:true, bg:"#eaf1f9", sidebar:"#e0eaf5", chrome:"#f0f5fc", surface:"#f8fbff", raised:"#dce9f8", line:"#a4b8cc", text:"#17283f", sub:"#334b65", muted:"#4b6076", accent:"#075c98", secondary:"#5545a4", chart:["#006889","#6243a1","#146449"], gradient:["#c5dff7","#d8d9f3"] },
} as const;
export type Theme = keyof typeof themes;
export const accents = { Cyan:"#58e4f2", Teal:"#46dccc", Lime:"#b9e958", Emerald:"#51db96", Blue:"#6db5ff", Violet:"#b99bff", Pink:"#f59bd8", Red:"#ff828e", Orange:"#ffb365", Neutral:"#a9b7c9" } as const;
export type AuroraEffects="full"|"balanced"|"reduced";
export type Motion="full"|"reduced"|"disabled";
export interface Appearance {
  theme:Theme; system:boolean; accent:string|null; effects:AuroraEffects; intensity:number; opacity:number;
  motion:Motion; density:"compact"|"standard"; sidebar:"auto"|"expanded"|"collapsed"; startup:boolean; closedGroups:string[];
}
export const defaults:Appearance={theme:"aurora",system:false,accent:null,effects:"balanced",intensity:70,opacity:100,
  motion:"full",density:"standard",sidebar:"auto",startup:true,closedGroups:[]};
const storageKey="aurora.appearance.v1";
const legacyKey="aurora.appearance.effects";
const isHex=(value:unknown):value is string=>typeof value==="string"&&/^#[\da-f]{6}$/i.test(value);
const select=<T extends string>(value:unknown, allowed:readonly T[], fallback:T):T =>
  typeof value==="string"&&(allowed as readonly string[]).includes(value)?value as T:fallback;
const bounded=(value:unknown,min:number,max:number,fallback:number)=> typeof value==="number"&&Number.isFinite(value)?
  Math.min(max,Math.max(min,Math.round(value))):fallback;

export function normalizeAppearance(value:unknown,legacy?:unknown):Appearance {
  const raw:Partial<Appearance>=value&&typeof value==="object"&&!Array.isArray(value)?value:{};
  return {
    theme:select(raw.theme,Object.keys(themes) as Theme[],defaults.theme),system:raw.system===true,
    accent:isHex(raw.accent)?raw.accent.toLowerCase():null,effects:select(raw.effects??legacy,["full","balanced","reduced"],defaults.effects),
    intensity:bounded(raw.intensity,0,100,defaults.intensity),opacity:bounded(raw.opacity,88,100,defaults.opacity),
    motion:select(raw.motion,["full","reduced","disabled"],defaults.motion),density:raw.density==="compact"?"compact":"standard",
    sidebar:select(raw.sidebar,["auto","expanded","collapsed"],defaults.sidebar),startup:typeof raw.startup==="boolean"?raw.startup:defaults.startup,
    closedGroups:Array.isArray(raw.closedGroups)?[...new Set(raw.closedGroups.filter((item):item is string=>typeof item==="string"&&/^[a-z-]{1,18}$/.test(item)))].slice(0,12):[],
  };
}
type AppearanceStorage = Pick<Storage,"getItem"|"setItem">;
export function readAppearance(storage:AppearanceStorage):Appearance {
  try {
    const value=storage.getItem(storageKey);
    const legacy=storage.getItem(legacyKey);
    if(value!==null) { try { return normalizeAppearance(JSON.parse(value),legacy); } catch { return normalizeAppearance(null,legacy); } }
    return normalizeAppearance(null,legacy);
  } catch { return normalizeAppearance(null); }
}
export function writeAppearance(storage:AppearanceStorage, value:Appearance) {
  const next=normalizeAppearance(value);
  storage.setItem(storageKey,JSON.stringify(next));
  return next;
}
const rgb=(color:string)=>[1,3,5].map(i=>parseInt(color.slice(i,i+2),16));
export function contrast(a:string,b:string) {
  const light=(c:string)=>rgb(c).reduce((sum,v,i)=>{
    const unit=v/255;
    return sum+[.2126,.7152,.0722][i]*(unit<=.04045?unit/12.92:((unit+.055)/1.055)**2.4);
  },0);
  const x=light(a),y=light(b);
  return (Math.max(x,y)+.05)/(Math.min(x,y)+.05);
}
export function readableAccent(raw:string, surfaces:readonly string[], light:boolean) {
  const input=isHex(raw)?raw:"#69e9f4";
  const toward=light?0:255;
  for(let amount=0;amount<=100;amount++) {
    const color="#"+rgb(input).map(v=>Math.round(v+(toward-v)*amount/100).toString(16).padStart(2,"0")).join("");
    if(surfaces.every(s=>contrast(color,s)>=4.5)) return color;
  }
  return light?"#000000":"#ffffff";
}
export function effectiveMotion(motion:Motion,reduce:boolean):Motion {
  return reduce&&motion==="full"?"reduced":motion;
}
export function resolveTheme(value:Appearance, light:boolean):Theme {
  return value.system?(light?"arctic":value.theme==="arctic"?"aurora":value.theme):value.theme;
}

let current:Appearance=defaults;
const listeners=new Set<()=>void>();
const systemActive=(query:string)=>typeof matchMedia==="function"&&matchMedia(query).matches;
function apply(value:Appearance) {
  const id=resolveTheme(value,systemActive("(prefers-color-scheme: light)"));
  const t=themes[id];
  const root=document.documentElement;
  const accent=readableAccent(value.accent??t.accent,[t.bg,t.sidebar,t.surface,t.raised,t.chrome],t.light);
  const accentFill=value.accent??accent;
  const accentInk=contrast(accentFill,"#ffffff")>contrast(accentFill,"#000000")?"#ffffff":"#000000";
  Object.assign(root.dataset,{auroraTheme:id,auroraEffects:value.effects,auroraMotion:effectiveMotion(value.motion,systemActive("(prefers-reduced-motion: reduce)")),
    auroraDensity:value.density,auroraSidebar:value.sidebar,auroraCustomAccent:String(!!value.accent),auroraTranslucent:String(value.opacity<100)});
  const palette={
    "--nexus-bg":t.bg,"--nexus-sidebar":t.sidebar,"--nexus-chrome":t.chrome,"--nexus-surface":t.surface,"--nexus-raised":t.raised,
    "--nexus-line":t.line,"--nexus-text":t.text,"--nexus-secondary":t.sub,"--nexus-muted":t.muted,
    "--nexus-accent":accent,"--accent-fill":accentFill,"--accent-ink":accentInk,"--nexus-violet":t.secondary,
    "--aurora-grad-a":t.gradient[0],"--aurora-grad-b":t.gradient[1],"--aurora-chart-a":t.chart[0],"--aurora-chart-b":t.chart[1],"--aurora-chart-c":t.chart[2],
    "--aurora-decoration":String(value.intensity/100),"--aurora-opacity":String(value.opacity/100),
  };
  for(const [key,token] of Object.entries(palette)) root.style.setProperty(key,token);
}
function update(value:Appearance) {
  current=value;apply(value);listeners.forEach(listener=>listener());
}
export function initializeAuroraAppearance() {
  try { current=readAppearance(localStorage); } catch { current=normalizeAppearance(null); }
  apply(current);
  for(const query of ["(prefers-color-scheme: light)","(prefers-reduced-motion: reduce)"]) {
    matchMedia(query).addEventListener("change",()=>update({...current}));
  }
  window.addEventListener("storage",event=>{if(event.key===storageKey||event.key===null) update(readAppearance(localStorage));});
  return current;
}
export function saveAppearance(patch:Partial<Appearance>) {
  const next=normalizeAppearance({...current,...patch});
  try {writeAppearance(localStorage,next);} catch {update(next);return false;}
  update(next);return true;
}
export const getAppearance=()=>current;
export function subscribeAppearance(listener:()=>void) {
  listeners.add(listener);return()=>{listeners.delete(listener);};
}
export const getMotion=()=>effectiveMotion(current.motion,systemActive("(prefers-reduced-motion: reduce)"));
