var JasperTurndown=(()=>{var m=Object.defineProperty;var G=Object.getOwnPropertyDescriptor;var X=Object.getOwnPropertyNames;var Y=Object.prototype.hasOwnProperty;var K=(e,r)=>{for(var t in r)m(e,t,{get:r[t],enumerable:!0})},z=(e,r,t,n)=>{if(r&&typeof r=="object"||typeof r=="function")for(let i of X(r))!Y.call(e,i)&&i!==t&&m(e,i,{get:()=>r[i],enumerable:!(n=G(r,i))||n.enumerable});return e};var q=e=>z(m({},"__esModule",{value:!0}),e);var Oe={};K(Oe,{default:()=>De,htmlToMarkdown:()=>W});function Q(e){for(var r=1;r<arguments.length;r++){var t=arguments[r];for(var n in t)Object.prototype.hasOwnProperty.call(t,n)&&(e[n]=t[n])}return e}function k(e,r){return Array(r+1).join(e)}function D(e){return e.replace(/^\n*/,"")}function O(e){for(var r=e.length;r>0&&e[r-1]===`
`;)r--;return e.substring(0,r)}function x(e){return O(D(e))}var J=["ADDRESS","ARTICLE","ASIDE","AUDIO","BLOCKQUOTE","BODY","CANVAS","CENTER","DD","DIR","DIV","DL","DT","FIELDSET","FIGCAPTION","FIGURE","FOOTER","FORM","FRAMESET","H1","H2","H3","H4","H5","H6","HEADER","HGROUP","HR","HTML","ISINDEX","LI","MAIN","MENU","NAV","NOFRAMES","NOSCRIPT","OL","OUTPUT","P","PRE","SECTION","TABLE","TBODY","TD","TFOOT","TH","THEAD","TR","UL"];function y(e){return A(e,J)}var B=["AREA","BASE","BR","COL","COMMAND","EMBED","HR","IMG","INPUT","KEYGEN","LINK","META","PARAM","SOURCE","TRACK","WBR"];function L(e){return A(e,B)}function Z(e){return M(e,B)}var P=["A","TABLE","THEAD","TBODY","TFOOT","TH","TD","IFRAME","SCRIPT","AUDIO","VIDEO"];function ee(e){return A(e,P)}function re(e){return M(e,P)}function A(e,r){return r.indexOf(e.nodeName)>=0}function M(e,r){return e.getElementsByTagName&&r.some(function(t){return e.getElementsByTagName(t).length})}var te=[[/\\/g,"\\\\"],[/\*/g,"\\*"],[/^-/g,"\\-"],[/^\+ /g,"\\+ "],[/^(=+)/g,"\\$1"],[/^(#{1,6}) /g,"\\$1 "],[/`/g,"\\`"],[/^~~~/g,"\\~~~"],[/\[/g,"\\["],[/\]/g,"\\]"],[/^>/g,"\\>"],[/_/g,"\\_"],[/^(\d+)\. /g,"$1\\. "]];function I(e){return te.reduce(function(r,t){return r.replace(t[0],t[1])},e)}var u={};u.paragraph={filter:"p",replacement:function(e){return`

`+e+`

`}};u.lineBreak={filter:"br",replacement:function(e,r,t){return t.br+`
`}};u.heading={filter:["h1","h2","h3","h4","h5","h6"],replacement:function(e,r,t){var n=Number(r.nodeName.charAt(1));if(t.headingStyle==="setext"&&n<3){var i=k(n===1?"=":"-",e.length);return`

`+e+`
`+i+`

`}else return`

`+k("#",n)+" "+e+`

`}};u.blockquote={filter:"blockquote",replacement:function(e){return e=x(e).replace(/^/gm,"> "),`

`+e+`

`}};u.list={filter:["ul","ol"],replacement:function(e,r){var t=r.parentNode;return t.nodeName==="LI"&&t.lastElementChild===r?`
`+e:`

`+e+`

`}};u.listItem={filter:"li",replacement:function(e,r,t){var n=t.bulletListMarker+"   ",i=r.parentNode;if(i.nodeName==="OL"){var a=i.getAttribute("start"),l=Array.prototype.indexOf.call(i.children,r);n=(a?Number(a)+l:l+1)+".  "}var s=/\n$/.test(e);return e=x(e)+(s?`
`:""),e=e.replace(/\n/gm,`
`+" ".repeat(n.length)),n+e+(r.nextSibling?`
`:"")}};u.indentedCodeBlock={filter:function(e,r){return r.codeBlockStyle==="indented"&&e.nodeName==="PRE"&&e.firstChild&&e.firstChild.nodeName==="CODE"},replacement:function(e,r,t){return`

    `+r.firstChild.textContent.replace(/\n/g,`
    `)+`

`}};u.fencedCodeBlock={filter:function(e,r){return r.codeBlockStyle==="fenced"&&e.nodeName==="PRE"&&e.firstChild&&e.firstChild.nodeName==="CODE"},replacement:function(e,r,t){for(var n=r.firstChild.getAttribute("class")||"",i=(n.match(/language-(\S+)/)||[null,""])[1],a=r.firstChild.textContent,l=t.fence.charAt(0),s=3,o=new RegExp("^"+l+"{3,}","gm"),f;f=o.exec(a);)f[0].length>=s&&(s=f[0].length+1);var d=k(l,s);return`

`+d+i+`
`+a.replace(/\n$/,"")+`
`+d+`

`}};u.horizontalRule={filter:"hr",replacement:function(e,r,t){return`

`+t.hr+`

`}};u.inlineLink={filter:function(e,r){return r.linkStyle==="inlined"&&e.nodeName==="A"&&e.getAttribute("href")},replacement:function(e,r){var t=T(r.getAttribute("href")),n=E(p(r.getAttribute("title"))),i=n?' "'+n+'"':"";return"["+e+"]("+t+i+")"}};u.referenceLink={filter:function(e,r){return r.linkStyle==="referenced"&&e.nodeName==="A"&&e.getAttribute("href")},replacement:function(e,r,t){var n=T(r.getAttribute("href")),i=p(r.getAttribute("title"));i&&(i=' "'+E(i)+'"');var a,l;switch(t.linkReferenceStyle){case"collapsed":a="["+e+"][]",l="["+e+"]: "+n+i;break;case"shortcut":a="["+e+"]",l="["+e+"]: "+n+i;break;default:var s=this.references.length+1;a="["+e+"]["+s+"]",l="["+s+"]: "+n+i}return this.references.push(l),a},references:[],append:function(e){var r="";return this.references.length&&(r=`

`+this.references.join(`
`)+`

`,this.references=[]),r}};u.emphasis={filter:["em","i"],replacement:function(e,r,t){return e.trim()?t.emDelimiter+e+t.emDelimiter:""}};u.strong={filter:["strong","b"],replacement:function(e,r,t){return e.trim()?t.strongDelimiter+e+t.strongDelimiter:""}};u.code={filter:function(e){var r=e.previousSibling||e.nextSibling,t=e.parentNode.nodeName==="PRE"&&!r;return e.nodeName==="CODE"&&!t},replacement:function(e){if(!e)return"";e=e.replace(/\r?\n|\r/g," ");for(var r=/^`|^ .*?[^ ].* $|`$/.test(e)?" ":"",t="`",n=e.match(/`+/gm)||[];n.indexOf(t)!==-1;)t=t+"`";return t+r+e+r+t}};u.image={filter:"img",replacement:function(e,r){var t=I(p(r.getAttribute("alt"))),n=T(r.getAttribute("src")||""),i=p(r.getAttribute("title")),a=i?' "'+E(i)+'"':"";return n?"!["+t+"]("+n+a+")":""}};function p(e){return e?e.replace(/(\n+\s*)+/g,`
`):""}function T(e){var r=e.replace(/([<>()])/g,"\\$1");return r.indexOf(" ")>=0?"<"+r+">":r}function E(e){return e.replace(/"/g,'\\"')}function H(e){this.options=e,this._keep=[],this._remove=[],this.blankRule={replacement:e.blankReplacement},this.keepReplacement=e.keepReplacement,this.defaultRule={replacement:e.defaultReplacement},this.array=[];for(var r in e.rules)this.array.push(e.rules[r])}H.prototype={add:function(e,r){this.array.unshift(r)},keep:function(e){this._keep.unshift({filter:e,replacement:this.keepReplacement})},remove:function(e){this._remove.unshift({filter:e,replacement:function(){return""}})},forNode:function(e){if(e.isBlank)return this.blankRule;var r;return(r=g(this.array,e,this.options))||(r=g(this._keep,e,this.options))||(r=g(this._remove,e,this.options))?r:this.defaultRule},forEach:function(e){for(var r=0;r<this.array.length;r++)e(this.array[r],r)}};function g(e,r,t){for(var n=0;n<e.length;n++){var i=e[n];if(ne(i,r,t))return i}}function ne(e,r,t){var n=e.filter;if(typeof n=="string"){if(n===r.nodeName.toLowerCase())return!0}else if(Array.isArray(n)){if(n.indexOf(r.nodeName.toLowerCase())>-1)return!0}else if(typeof n=="function"){if(n.call(e,r,t))return!0}else throw new TypeError("`filter` needs to be a string, array, or function")}function ie(e){var r=e.element,t=e.isBlock,n=e.isVoid,i=e.isPre||function(j){return j.nodeName==="PRE"};if(!(!r.firstChild||i(r))){for(var a=null,l=!1,s=null,o=w(s,r,i);o!==r;){if(o.nodeType===3||o.nodeType===4){var f=o.data.replace(/[ \r\n\t]+/g," ");if((!a||/ $/.test(a.data))&&!l&&f[0]===" "&&(f=f.substr(1)),!f){o=v(o);continue}o.data=f,a=o}else if(o.nodeType===1)t(o)||o.nodeName==="BR"?(a&&(a.data=a.data.replace(/ $/,"")),a=null,l=!1):n(o)||i(o)?(a=null,l=!0):a&&(l=!1);else{o=v(o);continue}var d=w(s,o,i);s=o,o=d}a&&(a.data=a.data.replace(/ $/,""),a.data||v(a))}}function v(e){var r=e.nextSibling||e.parentNode;return e.parentNode.removeChild(e),r}function w(e,r,t){return e&&e.parentNode===r||t(r)?r.nextSibling||r.parentNode:r.firstChild||r.nextSibling||r.parentNode}var C=typeof window<"u"?window:{};function ae(){var e=C.DOMParser,r=!1;try{new e().parseFromString("","text/html")&&(r=!0)}catch{}return r}function le(){var e=function(){};return oe()?e.prototype.parseFromString=function(r){var t=new window.ActiveXObject("htmlfile");return t.designMode="on",t.open(),t.write(r),t.close(),t}:e.prototype.parseFromString=function(r){var t=document.implementation.createHTMLDocument("");return t.open(),t.write(r),t.close(),t},e}function oe(){var e=!1;try{document.implementation.createHTMLDocument("").open()}catch{C.ActiveXObject&&(e=!0)}return e}var ue=ae()?C.DOMParser:le();function se(e,r){var t;if(typeof e=="string"){var n=fe().parseFromString('<x-turndown id="turndown-root">'+e+"</x-turndown>","text/html");t=n.getElementById("turndown-root")}else t=e.cloneNode(!0);return ie({element:t,isBlock:y,isVoid:L,isPre:r.preformattedCode?ce:null}),t}var N;function fe(){return N=N||new ue,N}function ce(e){return e.nodeName==="PRE"||e.nodeName==="CODE"}function he(e,r){return e.isBlock=y(e),e.isCode=e.nodeName==="CODE"||e.parentNode.isCode,e.isBlank=de(e),e.flankingWhitespace=pe(e,r),e}function de(e){return!L(e)&&!ee(e)&&/^\s*$/i.test(e.textContent)&&!Z(e)&&!re(e)}function pe(e,r){if(e.isBlock||r.preformattedCode&&e.isCode)return{leading:"",trailing:""};var t=me(e.textContent);return t.leadingAscii&&S("left",e,r)&&(t.leading=t.leadingNonAscii),t.trailingAscii&&S("right",e,r)&&(t.trailing=t.trailingNonAscii),{leading:t.leading,trailing:t.trailing}}function me(e){var r=e.match(/^(([ \t\r\n]*)(\s*))(?:(?=\S)[\s\S]*\S)?((\s*?)([ \t\r\n]*))$/);return{leading:r[1],leadingAscii:r[2],leadingNonAscii:r[3],trailing:r[4],trailingNonAscii:r[5],trailingAscii:r[6]}}function S(e,r,t){var n,i,a;return e==="left"?(n=r.previousSibling,i=/ $/):(n=r.nextSibling,i=/^ /),n&&(n.nodeType===3?a=i.test(n.nodeValue):t.preformattedCode&&n.nodeName==="CODE"?a=!1:n.nodeType===1&&!y(n)&&(a=i.test(n.textContent))),a}var ge=Array.prototype.reduce;function h(e){if(!(this instanceof h))return new h(e);var r={rules:u,headingStyle:"setext",hr:"* * *",bulletListMarker:"*",codeBlockStyle:"indented",fence:"```",emDelimiter:"_",strongDelimiter:"**",linkStyle:"inlined",linkReferenceStyle:"full",br:"  ",preformattedCode:!1,blankReplacement:function(t,n){return n.isBlock?`

`:""},keepReplacement:function(t,n){return n.isBlock?`

`+n.outerHTML+`

`:n.outerHTML},defaultReplacement:function(t,n){return n.isBlock?`

`+t+`

`:t}};this.options=Q({},r,e),this.rules=new H(this.options)}h.prototype={turndown:function(e){if(!ke(e))throw new TypeError(e+" is not a string, or an element/document/fragment node.");if(e==="")return"";var r=F.call(this,new se(e,this.options));return ve.call(this,r)},use:function(e){if(Array.isArray(e))for(var r=0;r<e.length;r++)this.use(e[r]);else if(typeof e=="function")e(this);else throw new TypeError("plugin must be a Function or an Array of Functions");return this},addRule:function(e,r){return this.rules.add(e,r),this},keep:function(e){return this.rules.keep(e),this},remove:function(e){return this.rules.remove(e),this},escape:function(e){return I(e)}};function F(e){var r=this;return ge.call(e.childNodes,function(t,n){n=new he(n,r.options);var i="";return n.nodeType===3?i=n.isCode?n.nodeValue:r.escape(n.nodeValue):n.nodeType===1&&(i=Ne.call(r,n)),$(t,i),t},[])}function ve(e){var r=this;return this.rules.forEach(function(t){typeof t.append=="function"&&$(e,t.append(r.options))}),e.join("").replace(/^[\t\r\n]+/,"").replace(/[\t\r\n\s]+$/,"")}function Ne(e){var r=this.rules.forNode(e),t=F.call(this,e).join(""),n=e.flankingWhitespace;return(n.leading||n.trailing)&&(t=t.trim()),n.leading+r.replacement(t,e,this.options)+n.trailing}function $(e,r){var t=e.pop()||"",n=O(t),i=D(r),a=Math.max(t.length-n.length,r.length-i.length),l=`

`.substring(0,a);n&&e.push(n),l&&e.push(l),i&&e.push(i)}function ke(e){return e!=null&&(typeof e=="string"||e.nodeType&&(e.nodeType===1||e.nodeType===9||e.nodeType===11))}var V=/highlight-(?:text|source)-([a-z0-9]+)/;function ye(e){e.addRule("highlightedCodeBlock",{filter:function(r){var t=r.firstChild;return r.nodeName==="DIV"&&V.test(r.className)&&t&&t.nodeName==="PRE"},replacement:function(r,t,n){var i=t.className||"",a=(i.match(V)||[null,""])[1];return`

`+n.fence+a+`
`+t.firstChild.textContent+`
`+n.fence+`

`}})}function Ae(e){e.addRule("strikethrough",{filter:["del","s","strike"],replacement:function(r){return"~"+r+"~"}})}var Te=Array.prototype.indexOf,Ee=Array.prototype.every,c={};c.tableCell={filter:["th","td"],replacement:function(e,r){return U(e,r)}};c.tableRow={filter:"tr",replacement:function(e,r){var t="",n={left:":--",right:"--:",center:":-:"};if(R(r))for(var i=0;i<r.childNodes.length;i++){var a="---",l=(r.childNodes[i].getAttribute("align")||"").toLowerCase();l&&(a=n[l]||a),t+=U(a,r.childNodes[i])}return`
`+e+(t?`
`+t:"")}};c.table={filter:function(e){return e.nodeName==="TABLE"&&R(e.rows[0])},replacement:function(e){return e=e.replace(`

`,`
`),`

`+e+`

`}};c.tableSection={filter:["thead","tbody","tfoot"],replacement:function(e){return e}};function R(e){var r=e.parentNode;return r.nodeName==="THEAD"||r.firstChild===e&&(r.nodeName==="TABLE"||Ce(r))&&Ee.call(e.childNodes,function(t){return t.nodeName==="TH"})}function Ce(e){var r=e.previousSibling;return e.nodeName==="TBODY"&&(!r||r.nodeName==="THEAD"&&/^\s*$/i.test(r.textContent))}function U(e,r){var t=Te.call(r.parentNode.childNodes,r),n=" ";return t===0&&(n="| "),n+e+" |"}function Re(e){e.keep(function(t){return t.nodeName==="TABLE"&&!R(t.rows[0])});for(var r in c)e.addRule(r,c[r])}function be(e){e.addRule("taskListItems",{filter:function(r){return r.type==="checkbox"&&r.parentNode.nodeName==="LI"},replacement:function(r,t){return(t.checked?"[x]":"[ ]")+" "}})}function _(e){e.use([ye,Ae,Re,be])}var b=null;function Se(){if(b)return b;let e=new h({headingStyle:"atx",codeBlockStyle:"fenced",bulletListMarker:"-",emDelimiter:"*",strongDelimiter:"**",linkStyle:"inlined"});return e.use(_),b=e,e}function W(e){return e?Se().turndown(e):""}var De={htmlToMarkdown:W};return q(Oe);})();
