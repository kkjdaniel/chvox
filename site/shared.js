// Used by every page.
const $=id=>document.getElementById(id);
const icon=(name,size,cls='')=>`<svg class="i ${cls}" width="${size}" height="${size}" aria-hidden="true"><use href="#i-${name}"/></svg>`;
async function detect(){
  const ua=navigator.userAgent,data=navigator.userAgentData;
  if(/Android/i.test(ua))return'android';
  if(/iPhone|iPad|iPod/.test(ua)||(/Macintosh/.test(ua)&&navigator.maxTouchPoints>1))return'ios';
  if(/CrOS/.test(ua))return'cros';
  if(/Windows/.test(ua)){
    try{const more=await data.getHighEntropyValues(['architecture']);if(more.architecture==='arm')return'arm'}catch{}
    return'windows';
  }
  if(/Macintosh/.test(ua))return'mac';
  return/Linux|X11/.test(ua)?'linux':'';
}

const brand=document.querySelector('.logo');
brand.onpointerenter=()=>brand.classList.add('hi');
brand.onanimationend=e=>{if(e.animationName==='rock')brand.classList.remove('hi')};

// The menu on phones. The dimmed page belongs to the header too, so a tap on it, or on a link, closes the menu.
const menu=$('menu'),unfolded=()=>menu.getAttribute('aria-expanded')==='true',unfold=on=>menu.setAttribute('aria-expanded',on);
document.querySelector('header').onclick=e=>unfold(!!e.target.closest('#menu')&&!unfolded());
addEventListener('scroll',()=>{if(unfolded())unfold(false)},{passive:true});
addEventListener('keydown',e=>{if(e.key==='Escape'&&unfolded()){unfold(false);menu.focus()}});

const calm=matchMedia('(prefers-reduced-motion:reduce)'),mix=(a,b,p)=>a+(b-a)*p,EYES=[72,128];
let mouse=null;
addEventListener('pointermove',e=>{mouse=e.pointerType==='touch'?null:[e.clientX,e.clientY]});
document.documentElement.addEventListener('pointerleave',()=>{mouse=null});
// The mouth talks, rounds into an "o" when he is curious, and smiles when he is fond of you.
function speak(el,level,curious=0,fond=0){
  const to=(talk,o,smile)=>mix(mix(talk,o,curious),smile,fond),open=to(12+30*level,10,20),top=to(0,10,0),half=to(24,8,24),bend=to(12,0,12);
  el.querySelector('.mouth').setAttribute('d',`M${100-half} ${to(104,117,104)}q${bend} ${-top} ${half} ${-top}t${half} ${top}q0 ${open} ${-half} ${open}t${-half} ${-open}z`);
}
// Both eyes look the same way, from between them, so that they never cross.
function follow(face,gaze,to,ease,near=0,lids=[1,1]){
  face.querySelectorAll('.eye>g').forEach((eye,k)=>{
    const g=gaze[k],dx=to?to[0]-100:0,dy=to?to[1]-78:0,far=Math.max(Math.hypot(dx,dy),30),wide=1+.15*near;
    g[0]+=(dx/far-g[0])*ease;g[1]+=(dy/far-g[1])*ease;
    const[x,y]=g,turned=Math.hypot(x,y);
    eye.setAttribute('transform',`translate(${EYES[k]+x*(9+3*near)} ${78+y*6}) scale(${wide} ${wide*lids[k]})`);
    eye.lastElementChild.setAttribute('transform',`translate(${x*4.5-3*turned} ${y*5.5+4*turned})`);
  });
}

// Anything that folds opens and closes smoothly, in every browser.
document.addEventListener('click',e=>{
  const line=e.target.closest('summary'),box=line?.parentElement;
  if(!box||calm.matches)return;
  e.preventDefault();
  const from=box.offsetHeight,closing=box.open&&!box.classList.contains('folding');
  box.move?.cancel();box.open=true;box.classList.toggle('folding',closing);box.style.overflow='clip';
  const to=closing?line.offsetHeight+box.offsetHeight-box.clientHeight:box.offsetHeight;
  const move=box.move=box.animate({height:[from+'px',to+'px']},{duration:280,easing:'ease-in-out',fill:'both'});
  // It stays at its last height until the box is really shut, or it would flash open for a moment.
  move.onfinish=()=>{if(closing){box.open=false;box.classList.remove('folding')}box.style.overflow='';move.cancel()};
  // The credits are the end of the page, so the page moves up to show them.
  if(!closing&&box.closest('footer'))(function show(){
    if(box.move!==move)return;
    scrollTo({top:Math.min(document.documentElement.scrollHeight-innerHeight,box.getBoundingClientRect().top+scrollY-20),behavior:'instant'});
    if(move.playState==='running')requestAnimationFrame(show);
  })();
});
