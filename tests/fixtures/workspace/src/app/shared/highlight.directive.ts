import { Directive, input } from '@angular/core';
@Directive({ selector: '[appHighlight]' })
export class HighlightDirective { appHighlight = input(''); }
