import type { MotionProps } from "framer-motion";
import { getMotion } from "./auroraAppearance";

export function workspaceEntrance():MotionProps {
  const mode=getMotion();
  if(mode==="disabled")return {initial:false,transition:{duration:0}};
  if(mode==="reduced")return {initial:{opacity:0.55},animate:{opacity:1},transition:{duration:0.08}};
  return {initial:{opacity:0,y:6},animate:{opacity:1,y:0},exit:{opacity:0,y:-4},transition:{duration:0.16,ease:"easeOut"}};
}
