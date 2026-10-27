/** Page-side checks for the owner order: left edge, flexible middle, search + captions. */
export function collectHeaderGaps() {
  const header = document.querySelector('header[data-region="banner"]');
  if (!header) return { gaps: [], issues: [{kind:'missing-header'}] };
  const shell = header.closest('[data-scope="shell"][data-part="root"]');
  const scale = shell.getBoundingClientRect().width / shell.clientWidth;
  const css = getComputedStyle(header);
  const token = parseFloat(css.getPropertyValue('--hub-header-gap')) || parseFloat(css.columnGap) || 8;
  const visible = node => node && !node.closest('[inert],[data-fit-hidden],[data-far]') &&
    node.checkVisibility({opacityProperty:true,visibilityProperty:true}) && node.getBoundingClientRect().width > .5;
  const box = node => { const r=node.getBoundingClientRect();return {name:node.getAttribute('aria-label')||node.dataset.part||node.textContent.trim(),left:r.left,right:r.right,top:r.top,bottom:r.bottom,width:r.width}; };
  const brand=header.querySelector('[data-header-cluster="left"]');
  const middle=header.querySelector('[data-header-middle]');
  const right=header.querySelector('[data-header-cluster="right"]');
  const search=header.querySelector('[data-scope="search-pill"][data-part="root"]');
  const issues=[],gaps=[];
  const gap=(cluster,a,b)=>{const value=Number(((b.left-a.right)/scale).toFixed(2));gaps.push({cluster,from:a.name,to:b.name,gap:value,token,limit:token+4});return value;};
  const adjacent=(cluster,nodes)=>{const row=nodes.filter(visible).map(box).sort((a,b)=>a.left-b.left);for(let i=1;i<row.length;i++)gap(cluster,row[i-1],row[i]);};
  if(!brand||!middle||!right||!search) return {gaps,issues:[{kind:'missing-header-region'}]};
  if(header.querySelector('[data-header-space]'))issues.push({kind:'detached-flexible-spacer'});
  if(!(brand.compareDocumentPosition(middle)&Node.DOCUMENT_POSITION_FOLLOWING)||!(middle.compareDocumentPosition(right)&Node.DOCUMENT_POSITION_FOLLOWING))issues.push({kind:'header-dom-order'});
  const b=box(brand),m=box(middle),r=box(right),s=box(search),h=box(header);
  adjacent('left-edge',[...brand.querySelectorAll('[data-shell-part="drawer-toggle"],[data-scope="shell"][data-part="wordmark"]')]);
  adjacent('right-edge',[search,...right.querySelectorAll('[data-scope="window-controls"] button')]);
  const start=gap('middle-start',b,m),end=gap('middle-end',m,s);
  if(Math.abs(start-token)>4||Math.abs(end-token)>4)issues.push({kind:'middle-boundary-gap',start,end,token});
  const children=[...middle.querySelectorAll('a[href],button')].filter(visible).map(node=>({node,...box(node)})).filter(c=>c.top<h.bottom&&c.bottom>h.top);
  // Scroll-clipped entries do not define the start of the visible dock.
  const first=children.filter(c=>{const clip=c.node.closest('[data-scroller]')?.getBoundingClientRect();return !clip||c.right>clip.left&&c.left<clip.right;}).sort((a,b)=>a.left-b.left)[0];
  if(first){const lead=gap('logo-to-content',b,first);if(lead<-.5)issues.push({kind:'middle-before-logo'});}
  const nav=middle.querySelector('[data-region="sysnav"][data-fit-axis="horizontal"]');
  if(nav&&box(nav).right>s.left+.5)issues.push({kind:'search-before-nav'});
  const dock=middle.querySelector('[data-region="switcher"]');
  if(nav&&dock&&getComputedStyle(dock).position!=='absolute'&&!(dock.compareDocumentPosition(nav)&Node.DOCUMENT_POSITION_FOLLOWING))issues.push({kind:'dock-nav-order'});
  const controls=[...right.querySelectorAll('[data-scope="window-controls"] button')].filter(visible);
  if(controls.length&&box(controls[0]).left<s.right-.5)issues.push({kind:'search-window-order'});
  const paddingRight=parseFloat(css.paddingRight)||0;
  if(Math.abs((h.right-r.right)/scale-paddingRight)>1)issues.push({kind:'right-edge-detached'});
  if((s.width/scale)>44)issues.push({kind:'search-not-icon',width:s.width/scale});
  const expectedWidth=(header.clientWidth-(parseFloat(css.paddingLeft)||0)-paddingRight)-b.width/scale-r.width/scale-2*token;
  if(Math.abs(m.width/scale-expectedWidth)>4)issues.push({kind:'middle-not-flexible',width:m.width/scale,expected:expectedWidth});
  const overflow=middle.querySelector('[data-destination="overflow"] button');
  const more=document.documentElement.lang.startsWith('tr')?'Di\u011fer':'More';
  if(visible(overflow)&&!overflow.getAttribute('aria-label')?.startsWith(more))issues.push({kind:'overflow-name',expected:more,actual:overflow.getAttribute('aria-label')});
  issues.push(...gaps.filter(g=>g.gap>g.limit).map(g=>({kind:'header-gap',...g})));
  return {gaps,issues,regions:{brand:b,middle:m,right:r,search:s}};
}
