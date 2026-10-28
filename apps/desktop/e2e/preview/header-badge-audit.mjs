/** Page-side badge containment, including Relay's shared cut-corner variables. */
export function collectHeaderBadges() {
  const header=document.querySelector('header[data-region="banner"]');
  if(!header)return {badges:[],issues:[]};
  const shell=header.closest('[data-scope="shell"][data-part="root"]');
  const scale=shell.getBoundingClientRect().width/shell.clientWidth;
  const visible=node=>!node.closest('[inert],[data-fit-hidden],[data-far]')&&node.checkVisibility({opacityProperty:true,visibilityProperty:true});
  const rect=node=>{const r=node.getBoundingClientRect();return {left:r.left,right:r.right,top:r.top,bottom:r.bottom,width:r.width,height:r.height};};
  const controls=[...header.querySelectorAll('button,a[href]')].filter(visible);
  const candidates=[...header.querySelectorAll('[data-scope="badge"][data-part="root"],[data-scope="switcher"][data-part="badge"],[data-scope="switcher"][data-part="dot"],[data-scope="switcher"][data-part="count"],[data-scope="horizon-beacon"][data-part="badge"],[data-scope="relay-door"][data-part="badge"]')].filter(visible).map(node=>({node,pseudo:false}));
  for(const node of header.querySelectorAll('[data-switcher-item][data-join-requests]')){
    const css=getComputedStyle(node,'::before');
    if(visible(node)&&css.content!=='none'&&parseFloat(css.width)<=12&&parseFloat(css.height)<=12)candidates.push({node,pseudo:true});
  }
  const badges=[],issues=[],lengths=new Map();
  const length=value=>{
    if(!value)return 0;
    if(lengths.has(value))return lengths.get(value);
    const probe=document.createElement('span');
    probe.style.cssText='position:fixed;visibility:hidden;height:0;padding:0;border:0;';probe.style.width=value;
    document.body.append(probe);const result=probe.getBoundingClientRect().width;probe.remove();lengths.set(value,result);return result;
  };
  for(const {node:badge,pseudo} of candidates){
    let b=rect(badge);
    if(pseudo){
      const css=getComputedStyle(badge,'::before'),width=parseFloat(css.width)*scale,height=parseFloat(css.height)*scale;
      const left=css.left==='auto'?b.right-(parseFloat(css.right)||0)*scale-width:b.left+(parseFloat(css.left)||0)*scale;
      const top=css.top==='auto'?b.bottom-(parseFloat(css.bottom)||0)*scale-height:b.top+(parseFloat(css.top)||0)*scale;
      b={left,right:left+width,top,bottom:top+height,width,height};
    }
    if(b.width<.5||b.height<.5)continue;
    const control=badge.closest('button,a[href]');
    if(!control){issues.push({kind:'badge-without-control',scope:badge.dataset.scope});continue;}
    const c=rect(control),name=control.getAttribute('aria-label')||control.textContent.trim();
    const scroller=badge.closest('[data-scroller]');
    if(scroller){const clip=rect(scroller);if(b.right<=clip.left||b.left>=clip.right||b.bottom<=clip.top||b.top>=clip.bottom)continue;}
    const record={control:name,scope:pseudo?'join-requests':badge.dataset.scope,text:pseudo?'':badge.textContent.trim(),badge:b,frame:c};
    badges.push(record);
    const glyph=control.querySelector('[data-part="icon"] svg')||control.querySelector('[data-part="thumb-frame"], [data-scope="horizon-beacon"][data-part="lens"]');
    if(glyph&&!pseudo&&/\d/.test(record.text)){
      const g=rect(glyph),overlap=Math.max(0,Math.min(b.right,g.right)-Math.max(b.left,g.left))*Math.max(0,Math.min(b.bottom,g.bottom)-Math.max(b.top,g.top));
      record.glyph=g;record.glyphOverlap=overlap/(g.width*g.height);
      if(record.glyphOverlap>.30+.001)issues.push({kind:'badge-covers-glyph',...record});
      const label=control.querySelector('[data-scope="sysnav"][data-part="label"], [data-nav-name]');
      const labelled=label&&visible(label)&&label.getBoundingClientRect().width>0;
      if(!labelled&&control.closest('[data-region="sysnav"]')&&/^\d{2}/.test(record.text))issues.push({kind:'icon-badge-not-capped',...record});
    }
    const label=badge.querySelector('[data-scope="badge"][data-part="label"]');
    if(label){
      const l=rect(label),css=getComputedStyle(label);
      if(label.scrollWidth>label.clientWidth+.5)issues.push({kind:'badge-text-truncated',...record});
      // Typography reserves transparent ink room with matching negative margins.
      const top=l.top+(parseFloat(css.paddingTop)||0)*scale,bottom=l.bottom-(parseFloat(css.paddingBottom)||0)*scale;
      if(l.left<b.left-.5||l.right>b.right+.5||top<b.top-.5||bottom>b.bottom+.5)issues.push({kind:'badge-text-outside-chip',...record});
    }
    const inset={left:(b.left-c.left)/scale,right:(c.right-b.right)/scale,top:(b.top-c.top)/scale,bottom:(c.bottom-b.bottom)/scale};
    if(Object.values(inset).some(v=>v<-.5))issues.push({kind:'badge-outside-frame',...record});
    for(const neighbour of controls){
      if(neighbour===control||control.contains(neighbour)||neighbour.contains(control))continue;
      const n=rect(neighbour);
      if(Math.min(b.right,n.right)-Math.max(b.left,n.left)>.5&&Math.min(b.bottom,n.bottom)-Math.max(b.top,n.top)>.5)
        issues.push({kind:'badge-overlaps-neighbour',control:name,neighbour:neighbour.getAttribute('aria-label'),text:record.text});
    }
    if(document.documentElement.classList.contains('hub-exp-relay')){
      const styles=[getComputedStyle(control),getComputedStyle(control,'::before'),getComputedStyle(control,'::after')];
      for(const [corner,a,d] of [['tl','top','left'],['tr','top','right'],['bl','bottom','left'],['br','bottom','right']]){
        const cut=Math.max(...styles.map(css=>length(css.getPropertyValue(`--hub-cut-${corner}`).trim())));
        if(cut>0&&inset[a]+inset[d]<cut+.5)issues.push({kind:'badge-crosses-cut',control:name,corner,cut,inset});
      }
    }
  }
  for(let i=0;i<badges.length;i++)for(let j=i+1;j<badges.length;j++){
    const a=badges[i],b=badges[j];
    if(a.control!==b.control||a.frame.left!==b.frame.left||a.frame.top!==b.frame.top)continue;
    if(Math.min(a.badge.right,b.badge.right)-Math.max(a.badge.left,b.badge.left)>.5&&Math.min(a.badge.bottom,b.badge.bottom)-Math.max(a.badge.top,b.badge.top)>.5)
      issues.push({kind:'badge-overlaps-badge',control:a.control,a:a.scope,b:b.scope});
  }
  return {badges,issues};
}
