import { NgModule } from '@angular/core';
import { RouterModule, Routes } from '@angular/router';
import { SharedModule } from './shared.module';
import { CoreModule } from './core.module';
import { ConstModule } from './misc.module';

const routes: Routes = [
  { path: 'feature', loadChildren: () => import('./feature/feature.module').then(m => m.FeatureModule) },
  { path: 'old', loadChildren: './old/old.module#OldModule' },  // Angular < 8 string form
  { path: 'default', loadChildren: () => import('./default/default.module') },
];
const SHARED_MODULES = [ConstModule];                           // kept: listed in a const array

@NgModule({
  imports: [SharedModule, CoreModule.forRoot(), RouterModule.forRoot(routes), ...SHARED_MODULES],
})
export class AppModule {}
