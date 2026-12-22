import { AfterViewInit, Component, QueryList, ViewChild, ViewChildren, viewChild } from '@angular/core';
import { StepComponent } from './step.component';
@Component({
  selector: 'app-stepper',
  imports: [StepComponent],
  template: `<app-step title="One" /><app-step title="Two" />`,
})
export class StepperComponent implements AfterViewInit {
  @ViewChild(StepComponent) step!: StepComponent;
  @ViewChildren(StepComponent) steps!: QueryList<StepComponent>;
  lastStep = viewChild.required(StepComponent);
  private draft = { locked: false };        // not a query: must not keep StepComponent.locked

  ngAfterViewInit() {
    this.step.active = true;
    this.steps.last.complete = true;
    console.log(this.lastStep().badge());
    this.step?.entered.subscribe();
    this.draft.locked = true;
  }
}
