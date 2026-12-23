// Release labels are for people. All selections still use immutable IDs.
import {element,field,short} from "./ui.js";

export function versionText(image){
  return image?.image_version ? "镜像版本 "+image.image_version : "版本未标注";
}

export function imageCaption(image){
  const title=image.title||image.spec?.name||image.name;
  const id=image.version_id || image.id || image.name?.replace(/^qemu-/,"");
  return [title,image.image_version||"版本未标注",id?"ID "+short(id.replace(/^qemu-/,"")):null].filter(Boolean).join(" · ");
}

export function imageVersionField({required=false,value=""}={}){
  const control=field(required?"镜像版本（必填）":"镜像版本（可选）",value,"text",{
    name:"image_version",required,maxLength:48,spellcheck:false,autocapitalize:"off",
    placeholder:"例如 v4.0.1",pattern:"(?=.*[0-9])[a-zA-Z0-9](?:[a-zA-Z0-9._+\\-]*[a-zA-Z0-9])?"
  });
  const {input,label}=control;
  const hint=element("small","例如 v4.0.1。最多 48 位，须含数字，以英文字母或数字开头和结尾，中间可用 . _ + -。");
  input.id="image-version-"+crypto.randomUUID();
  label.htmlFor=input.id;
  hint.id=input.id+"-hint";
  input.setAttribute("aria-describedby",hint.id);
  label.append(hint);
  input.addEventListener("invalid",()=>{
    input.setCustomValidity(input.validity.valueMissing?"请填写镜像版本。":"请填写有效版本，例如 v4.0.1。");
  });
  input.addEventListener("input",()=>input.setCustomValidity(""));
  return control;
}

// Never infer a release from an OS, Office year, ID or digest. Do not retain
// a guessed version when the chosen disk changes. Preserve deliberate edits.
export function suggestImageMetadata(name,version){
  let suggestedName="",suggestedVersion="";
  return filename=>{
    const stem=(filename||"").replace(/\.(qcow2|raw|img)$/i,"");
    const match=stem.match(/^(.*?)[ _.-]+(v[0-9]+(?:\.[0-9]+){1,3}(?:[-+][a-z0-9]+(?:[._+-][a-z0-9]+)*)?)$/i);
    const release=match && match[1].trim() && match[2].length<=48?match[2]:"";
    const next=(release?match[1]:stem).trim().slice(0,60);
    if(!name.value||name.value===suggestedName){
      name.value=next;
      suggestedName=next;
    }
    if(!version.value||version.value===suggestedVersion){
      version.value=release;
      version.setCustomValidity("");
      suggestedVersion=release;
    }
  };
}
