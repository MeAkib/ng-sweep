import { Component, inject, ViewContainerRef } from '@angular/core';
import { UserCardComponent } from './users/user-card.component';
import { OldDashboardComponent } from './legacy/old-dashboard.component';
import { HighlightDirective } from './shared/highlight.directive';
import { PermissionDirective } from './shared/permission.directive';
import { TimeAgoPipe } from './shared/time-ago.pipe';
import { LegacyCurrencyPipe } from './legacy/legacy-currency.pipe';
import { TextFieldComponent } from './forms/text-field.component';
import { ChipComponent } from './shared/chip.component';
import { DialogComponent } from './dialog/dialog.component';
import { StepperComponent } from './stepper/stepper.component';
import { UserService } from './users/user.service';

@Component({
  selector: 'app-root',
  imports: [UserCardComponent, OldDashboardComponent, HighlightDirective, PermissionDirective,
            TimeAgoPipe, LegacyCurrencyPipe, TextFieldComponent, ChipComponent, StepperComponent],
  templateUrl: './app.component.html',
})
export class AppComponent {
  private users = inject(UserService);
  private vcr = inject(ViewContainerRef);
  selected = 0;

  openDialog() {
    const ref = this.vcr.createComponent(DialogComponent);
    ref.setInput('heading', 'Hello');
  }
}
