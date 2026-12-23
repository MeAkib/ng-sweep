import { moduleMetadata } from '@storybook/angular';
import { StoryOnlyModule } from './misc.module';
export default { title: 'Widgets', decorators: [moduleMetadata({ imports: [StoryOnlyModule] })] };
