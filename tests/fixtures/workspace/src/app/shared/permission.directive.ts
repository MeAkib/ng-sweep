import { Directive, Input, TemplateRef, ViewContainerRef } from '@angular/core';
@Directive({ selector: '[appPermission]' })
export class PermissionDirective {
  @Input() appPermission = '';
  @Input() appPermissionElse?: TemplateRef<unknown>;   // never bound: unused-input
}
