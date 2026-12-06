import { Component, model } from '@angular/core';
import { TooltipDirective } from './tooltip.directive';
@Component({
  selector: 'app-chip',
  template: '<span>chip</span>',
  hostDirectives: [{ directive: TooltipDirective, inputs: ['tooltipText'] }],
})
export class ChipComponent { color = model('grey'); }
