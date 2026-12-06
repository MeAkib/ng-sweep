import { Directive, Input } from '@angular/core';
@Directive()
export abstract class BaseInputDirective {
  @Input() disabled = false;
  @Input() readonly = false;               // never bound by any subclass usage: unused-input
}
