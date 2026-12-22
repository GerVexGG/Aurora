import { useEffect, useState } from "react";
import { Check, RotateCcw } from "lucide-react";
import { useAppearance } from "../../hooks/useAppearance";
import { accents, contrast, defaults, resolveTheme, saveAppearance, themes, type Appearance, type Theme } from "../../lib/auroraAppearance";
import { Feedback } from "../ui/Feedback";

export function AppearanceSettings() {
  const appearance=useAppearance();
  const [error,setError]=useState(false);
  const theme=resolveTheme(appearance,matchMedia("(prefers-color-scheme: light)").matches);
  const palette=themes[theme];
  const [hex,setHex]=useState(appearance.accent??palette.accent);
  useEffect(()=>setHex(appearance.accent??palette.accent),[appearance.accent,palette.accent]);
  const valid=/^#[0-9a-f]{6}$/i.test(hex);
  const update=(patch:Partial<Appearance>)=>setError(!saveAppearance(patch));
  return <section className="nexus-panel av-appearance" aria-labelledby="appearance-title">
    <div className="av-appearance-head"><h3 id="appearance-title">Оформление</h3>
      <button type="button" className="nexus-button" onClick={()=>update(defaults)}><RotateCcw size={15}/> Сбросить по умолчанию</button></div>
    <label className="av-setting-check"><input type="checkbox" checked={appearance.system} onChange={e=>update({system:e.target.checked})}/> Следовать светлому или тёмному режиму Windows</label>
    <div className="av-theme-grid" role="group" aria-label="Темы оформления">
      {(Object.keys(themes) as Theme[]).map(id=>{
        const t=themes[id];
        return <button key={id} type="button" className="av-theme-card" aria-pressed={theme===id}
          onClick={()=>update({theme:id,system:false})}>
          <span className="av-theme-sample" style={{background:t.bg,borderColor:t.line}}>
            <span style={{background:t.sidebar}}/><span style={{background:t.surface}}><i style={{background:t.accent}}/><i style={{background:t.secondary}}/></span>
          </span>
          <span>{t.label} {theme===id&&<Check size={14} aria-hidden="true"/>}</span>
        </button>;
      })}
    </div>
    <div className="av-accent-section">
      <h4>Цвет акцента</h4>
      <div className="av-accent-grid" role="group" aria-label="Готовые цвета">
        {Object.entries(accents).map(([name,color])=><button key={name} type="button" title={name} aria-label={name} aria-pressed={appearance.accent===color}
          style={{background:color,color:contrast(color,"#fffFFF")>contrast(color,"#000000")?"#fff":"#000"}} onClick={()=>update({accent:color})}>{appearance.accent===color&&<Check size={15}/>}</button>)}
      </div>
      <div className="av-custom-accent">
        <label>Свой цвет <input type="color" value={valid?hex:palette.accent} onChange={e=>{setHex(e.target.value);update({accent:e.target.value});}}/></label>
        <form onSubmit={e=>{e.preventDefault();if(valid)update({accent:hex});}}>
          <input aria-label="HEX акцента" aria-invalid={!valid} maxLength={7} value={hex} onChange={e=>setHex(e.target.value)} spellCheck={false}/>
          <button type="submit" className="nexus-button" disabled={!valid}>Применить</button>
        </form>
        <button className="nexus-button" type="button" onClick={()=>{update({accent:null});setHex(palette.accent);}}>Цвет темы</button>
        <span className="av-accent-preview">Предпросмотр</span>
      </div>
      {!valid&&<p role="status" className="av-accent-hint">Введите # и шесть шестнадцатеричных цифр.</p>}
      {valid&&contrast(hex,palette.surface)<4.5&&<p className="av-accent-hint">AURORA корректирует яркость акцента для текста и фокуса.</p>}
    </div>
    <div className="av-appearance-options">
      <label>Режим эффектов <select value={appearance.effects} onChange={e=>update({effects:e.target.value as Appearance["effects"]})}><option value="full">Сияние</option><option value="balanced">Баланс</option><option value="reduced">Минимум</option></select></label>
      <label>Анимации <select value={appearance.motion} onChange={e=>update({motion:e.target.value as Appearance["motion"]})}><option value="full">Полные</option><option value="reduced">Сокращённые</option><option value="disabled">Выключены</option></select></label>
      <label>Плотность <select value={appearance.density} onChange={e=>update({density:e.target.value as Appearance["density"]})}><option value="standard">Стандартная</option><option value="compact">Компактная</option></select></label>
      <label>Боковая панель <select value={appearance.sidebar} onChange={e=>update({sidebar:e.target.value as Appearance["sidebar"]})}><option value="auto">Автоматически</option><option value="expanded">Развёрнута</option><option value="collapsed">Свёрнута</option></select></label>
      <label>Интенсивность фона <output>{appearance.intensity}%</output><input type="range" min={0} max={100} value={appearance.intensity} onChange={e=>update({intensity:e.target.valueAsNumber})}/></label>
      <label>Непрозрачность поверхностей <output>{appearance.opacity}%</output><input type="range" min={88} max={100} value={appearance.opacity} onChange={e=>update({opacity:e.target.valueAsNumber})}/></label>
    </div>
    <label className="av-setting-check"><input type="checkbox" checked={appearance.startup} onChange={e=>update({startup:e.target.checked})}/> Заставка при запуске</label>
    {error&&<Feedback kind="error" title="Не удалось сохранить оформление в профиле." detail="Изменение действует до закрытия приложения."/>}
  </section>;
}
