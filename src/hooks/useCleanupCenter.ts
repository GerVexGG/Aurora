import { useState, useMemo, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { CleanupCategory, CleanupReport } from "../lib/studio";
import { canSelectCleanup } from "../lib/cleanupSelection";
import { message } from "../lib/auroraCore";

type Preview={ id:string; categories:CleanupCategory[]; elapsed_ms:number };
export type SelectedFile = {id:number;category:string;name:string;logical:number;allocated:number};

export function useCleanupCenter(isElevatedAdmin: boolean) {
  const [preview,setPreview]=useState<Preview>();
  const [selectedCleanupIds,setSelectedCleanupIds]=useState<string[]>([]);
  const [isScanningCleanup,setIsScanningCleanup]=useState(false);
  const [isCleaning,setIsCleaning]=useState(false);
  const [confirmCleanupOpen,setConfirmCleanupOpen]=useState(false);
  const [cleanupReport,setCleanupReport]=useState<CleanupReport|null>(null);
  const [cleanupError,setCleanupError]=useState<string|null>(null);
  const [verifyError,setVerifyError]=useState<string|null>(null);
  const [verified,setVerified]=useState(false);
  const busy=useRef(false);
  const cleanupCategories=useMemo(()=>preview?.categories??[],[preview]);
  const handleAnalyzeCleanup=useCallback(async()=>{
    if(busy.current)return;
    busy.current=true;
    setIsScanningCleanup(true);setCleanupError(null);setConfirmCleanupOpen(false);setVerifyError(null);
    try{
      const response=await invoke<Preview>("scan_cleanup_targets");
      setPreview(response);setSelectedCleanupIds([]);
      setVerified(Boolean(cleanupReport));
    }catch(error){setCleanupError(message(error));}
    finally{busy.current=false;setIsScanningCleanup(false);}
  },[cleanupReport]);

  const handleToggleCleanupCategory=useCallback((id:string)=>{
    const category=cleanupCategories.find(row=>row.id===id);
    if(busy.current||!category||!canSelectCleanup(category,isElevatedAdmin))return;
    setConfirmCleanupOpen(false);
    setSelectedCleanupIds(prev=>prev.includes(id)?prev.filter(x=>x!==id):[...prev,id]);
  },[cleanupCategories,isElevatedAdmin]);

  const handleExecuteCleanup=useCallback(async(file?:SelectedFile)=>{
    if(busy.current||!preview)return;
    const categories=file?[file.category]:selectedCleanupIds;
    if(!categories.length)return;
    busy.current=true;setIsCleaning(true);setConfirmCleanupOpen(false);setCleanupError(null);setVerifyError(null);setVerified(false);
    try{
      const report=await invoke<CleanupReport>("execute_cleanup",{preview:preview.id,categoryIds:categories,fileId:file?.id??null,confirmed:true});
      setCleanupReport(report);
      // The backend consumes the approval. A fresh scan verifies the post-cleanup state.
      setPreview(undefined);setSelectedCleanupIds([]);
      try{
        const refreshed=await invoke<Preview>("scan_cleanup_targets");
        setPreview(refreshed);setVerified(true);
      }catch(error){setVerifyError(message(error));}
    }catch(error){setCleanupError(message(error));}
    finally{busy.current=false;setIsCleaning(false);}
  },[preview,selectedCleanupIds]);

  return {
    preview,cleanupCategories,selectedCleanupIds,setSelectedCleanupIds,isScanningCleanup,isCleaning,
    confirmCleanupOpen,setConfirmCleanupOpen,cleanupReport,cleanupError,
    handleAnalyzeCleanup,handleScanCleanup:handleAnalyzeCleanup,handleToggleCleanupCategory,handleExecuteCleanup,
    verified,verifyError,
  };
}
