import { Directive, input } from '@angular/core';
// Only used as a host directive: inputs are not checked.
@Directive({ selector: '[appTooltip]' })
export class TooltipDirective { tooltipText = input(''); tooltipDelay = input(0); }
