import { ModuleWithProviders, NgModule } from '@angular/core';
@NgModule({})
export class CoreModule {                 // kept: imported as CoreModule.forRoot()
  static forRoot(): ModuleWithProviders<CoreModule> {
    return { ngModule: CoreModule, providers: [] };
  }
}
