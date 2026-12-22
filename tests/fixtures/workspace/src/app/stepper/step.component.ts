import { Component, EventEmitter, Input, Output, input } from '@angular/core';
@Component({
  selector: 'app-step',
  template: `<h3>{{ title }}</h3>`,
})
export class StepComponent {
  @Input() title = '';                      // bound in the template
  @Input() active = false;                  // kept: set through @ViewChild
  @Input() complete = false;                // kept: set through @ViewChildren(...).last
  badge = input(0);                         // kept: read through viewChild()
  @Input() locked = false;                  // never bound; set only through a plain field: unused-input
  @Output() entered = new EventEmitter();   // kept: subscribed through @ViewChild
}
